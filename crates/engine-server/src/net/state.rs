use std::collections::VecDeque;
use std::net::SocketAddr;

use bytes::Bytes;
use engine_bus::{Bus, PeerId, SeatClaim, SimCommand, Via};
use engine_manager::RoomRegistry;
use engine_net::{MioPoller, MioWsConn, ReliableUdpState, WebRtcPeer};
use engine_webrtc_protocol::FragmentAssembler;
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use slotmap::{Key, KeyData, SlotMap, new_key_type};
use smallvec::SmallVec;
use smol_str::SmolStr;
use tracing::debug;

use super::demux::PeerRoute;
use super::options::PumpOptions;
use super::pump::push_decoded_input;

new_key_type! {
    pub struct PeerKey;
}

/// Messages buffered while the simulation is still seating a peer.
const MAX_QUEUED_MESSAGES: usize = 32;
/// Pause before asking again after the simulation refused a peer.
const REFUSED_RETRY_MS: u64 = 1_000;
/// Connections that never got a seat are dropped after this long without traffic.
const UNBOUND_IDLE_TIMEOUT_MS: u64 = 10_000;
/// How long a kicked address is ignored.
const KICK_BAN_MS: u64 = 5_000;

pub(crate) struct PeerEntry {
    pub peer_id: PeerId,
    pub route: PeerRoute,
    pub bound_player: Option<i64>,
    pub room_override: Option<SmolStr>,
    pub seat: SeatClaim,
    /// WebSocket only: the handshake passed admission.
    pub ws_admitted: bool,
    pub pending_bind: Option<oneshot::Receiver<i64>>,
    pub queued: VecDeque<(Via, Bytes)>,
    pub refused_until: u64,
    pub last_seen: u64,
    pub last_rtt_report: u64,
    pub voice_window_start: u64,
    pub voice_in_window: u32,
    pub reliable_udp: Option<ReliableUdpState>,
    pub frag_assembler: Option<FragmentAssembler>,
    pub webrtc: Option<WebRtcPeer>,
    pub ws: Option<MioWsConn>,
}

pub(crate) struct NetState {
    pub peers: SlotMap<PeerKey, PeerEntry>,
    pub peer_keys: FxHashMap<PeerId, PeerKey>,
    pub addr_peers: FxHashMap<SocketAddr, PeerKey>,
    pub webrtc_addrs: FxHashMap<SocketAddr, PeerKey>,
    pub quic_handles: FxHashMap<ConnectionHandle, PeerKey>,
    /// Signaling identity -> current WebRTC peer.
    pub rtc_signals: FxHashMap<PeerId, PeerKey>,
    pub voice_inbox: SmallVec<[(PeerKey, u16, Bytes); 16]>,
    pub webrtc_count: usize,
    pub reliable_count: usize,
    pub options: PumpOptions,
    /// Peers waiting for the simulation's answer.
    pub pending: Vec<PeerKey>,
    /// `DropPeer` commands that did not fit into the command queue yet.
    pending_drops: VecDeque<PeerId>,
    pub banned: FxHashMap<PeerId, u64>,
    pub quic_closing: Vec<ConnectionHandle>,
    /// Rooms whose claimed reservation will never be turned into a seat.
    pub orphaned_reservations: Vec<SmolStr>,
    next_connection: u64,
}

impl NetState {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_options(PumpOptions::default())
    }

    pub fn with_options(options: PumpOptions) -> Self {
        Self {
            peers: SlotMap::with_key(),
            peer_keys: FxHashMap::default(),
            addr_peers: FxHashMap::default(),
            webrtc_addrs: FxHashMap::default(),
            quic_handles: FxHashMap::default(),
            rtc_signals: FxHashMap::default(),
            voice_inbox: SmallVec::new(),
            webrtc_count: 0,
            reliable_count: 0,
            options,
            pending: Vec::new(),
            pending_drops: VecDeque::new(),
            banned: FxHashMap::default(),
            quic_closing: Vec::new(),
            orphaned_reservations: Vec::new(),
            next_connection: 0,
        }
    }

    /// Never-repeating number for building connection identities.
    pub fn next_connection_id(&mut self) -> u64 {
        self.next_connection += 1;
        self.next_connection
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.peers.len() >= self.options.max_peers
    }

    #[inline]
    pub fn ws_token(key: PeerKey) -> usize {
        key.data().as_ffi() as usize
    }

    #[inline]
    pub fn key_from_ws_token(tok: usize) -> PeerKey {
        PeerKey::from(KeyData::from_ffi(tok as u64))
    }

    pub fn insert_peer(&mut self, peer_id: PeerId, route: PeerRoute, now_ms: u64) -> PeerKey {
        if let Some(&existing) = self.peer_keys.get(&peer_id) {
            if let Some(entry) = self.peers.get_mut(existing) {
                entry.route = route;
                entry.last_seen = now_ms;
            }
            return existing;
        }
        let key = self.peers.insert(PeerEntry {
            peer_id: peer_id.clone(),
            route,
            bound_player: None,
            room_override: None,
            seat: SeatClaim::Open,
            ws_admitted: false,
            pending_bind: None,
            queued: VecDeque::new(),
            refused_until: 0,
            last_seen: now_ms,
            last_rtt_report: 0,
            voice_window_start: 0,
            voice_in_window: 0,
            reliable_udp: None,
            frag_assembler: None,
            webrtc: None,
            ws: None,
        });
        self.peer_keys.insert(peer_id, key);
        match route {
            PeerRoute::Udp(addr) => {
                self.addr_peers.insert(addr, key);
            }
            PeerRoute::Quic(handle) => {
                self.quic_handles.insert(handle, key);
            }
            PeerRoute::Ws | PeerRoute::WebRtc => {}
        }
        key
    }

    /// The peer's player id, or `None` while it is not seated. Never blocks: an
    /// unseated peer gets a bind request whose answer [`Self::poll_bindings`] collects.
    pub fn ensure_bound(
        &mut self,
        key: PeerKey,
        bus: &Bus,
        default_room: &str,
        now_ms: u64,
    ) -> Option<i64> {
        let require_ticket = self.options.require_seat_ticket;
        let entry = self.peers.get_mut(key)?;
        if let Some(pid) = entry.bound_player {
            return Some(pid);
        }
        if entry.pending_bind.is_some()
            || now_ms < entry.refused_until
            || (require_ticket && entry.seat == SeatClaim::Open)
        {
            return None;
        }
        let room = entry.room_override.as_deref().unwrap_or(default_room);
        let (tx, rx) = oneshot::channel();
        let command = SimCommand::BindPeer {
            peer_id: entry.peer_id.clone(),
            room: room.into(),
            seat: entry.seat.clone(),
            reply: tx,
        };
        if bus.commands.tx.try_send(command).is_ok() {
            entry.pending_bind = Some(rx);
            self.pending.push(key);
        }
        None
    }

    /// Forward a complete client message, holding it until the peer is seated.
    pub fn deliver(
        &mut self,
        key: PeerKey,
        bus: &Bus,
        default_room: &str,
        via: Via,
        raw: &[u8],
        now_ms: u64,
    ) {
        if let Some(pid) = self.ensure_bound(key, bus, default_room, now_ms) {
            push_decoded_input(bus, self, key, pid, via, raw);
            return;
        }
        let require_ticket = self.options.require_seat_ticket;
        if let Some(entry) = self.peers.get_mut(key)
            && entry.pending_bind.is_some()
            && !(require_ticket && entry.seat == SeatClaim::Open)
            && entry.queued.len() < MAX_QUEUED_MESSAGES
        {
            entry.queued.push_back((via, Bytes::copy_from_slice(raw)));
        }
    }

    /// Collect bind answers. Returns WebSocket peers the simulation refused.
    pub fn poll_bindings(&mut self, bus: &Bus, now_ms: u64) -> SmallVec<[PeerKey; 4]> {
        let mut refused = SmallVec::new();
        if self.pending.is_empty() {
            return refused;
        }
        let waiting = std::mem::take(&mut self.pending);
        for key in waiting {
            let Some(entry) = self.peers.get_mut(key) else {
                continue;
            };
            let Some(rx) = entry.pending_bind.as_ref() else {
                continue;
            };
            match rx.try_recv() {
                Ok(pid) if pid > 0 => {
                    entry.pending_bind = None;
                    entry.bound_player = Some(pid);
                    for (via, raw) in std::mem::take(&mut entry.queued) {
                        push_decoded_input(bus, self, key, pid, via, &raw);
                    }
                }
                Err(oneshot::TryRecvError::Empty) => self.pending.push(key),
                Ok(_) | Err(oneshot::TryRecvError::Disconnected) => {
                    entry.pending_bind = None;
                    entry.queued.clear();
                    entry.refused_until = now_ms.saturating_add(REFUSED_RETRY_MS);
                    // The ticket is spent; a retry competes for an open seat.
                    entry.seat = SeatClaim::Open;
                    if matches!(entry.route, PeerRoute::Ws) {
                        refused.push(key);
                    }
                }
            }
        }
        refused
    }

    /// Handle a join handshake carrying a seat token. Returns `false` if the token
    /// was rejected.
    pub fn join_with_token(
        &mut self,
        key: PeerKey,
        token: &str,
        rooms: Option<&RoomRegistry>,
        bus: &Bus,
        default_room: &str,
        now_ms: u64,
    ) -> bool {
        match self.peers.get(key) {
            // Already holding a ticket: a repeated join changes nothing.
            Some(entry) if entry.seat != SeatClaim::Open => return true,
            Some(_) => {}
            None => return false,
        }
        let Some((room, seat)) = rooms.and_then(|reg| claim_token(reg, token)) else {
            debug!("rejected seat token");
            return false;
        };
        let Some(entry) = self.peers.get_mut(key) else {
            return false;
        };
        // Leave a default-room seat taken before the join arrived.
        if entry.bound_player.take().is_some() || entry.pending_bind.take().is_some() {
            let peer_id = entry.peer_id.clone();
            self.drop_in_sim(peer_id, bus);
        }
        if let Some(entry) = self.peers.get_mut(key) {
            entry.room_override = Some(room);
            entry.seat = seat;
            entry.refused_until = 0;
        }
        self.ensure_bound(key, bus, default_room, now_ms);
        true
    }

    fn drop_in_sim(&mut self, peer_id: PeerId, bus: &Bus) {
        self.pending_drops.push_back(peer_id);
        self.flush_drops(bus);
    }

    /// Deliver queued `DropPeer` commands in order.
    pub fn flush_drops(&mut self, bus: &Bus) {
        while let Some(peer_id) = self.pending_drops.front() {
            let command = SimCommand::DropPeer {
                peer_id: peer_id.clone(),
            };
            if bus.commands.tx.try_send(command).is_err() {
                break;
            }
            self.pending_drops.pop_front();
        }
    }

    #[inline]
    pub fn ensure_reliable_udp(&mut self, key: PeerKey) -> Option<&mut ReliableUdpState> {
        let entry = self.peers.get_mut(key)?;
        if entry.reliable_udp.is_none() {
            entry.reliable_udp = Some(ReliableUdpState::default());
            self.reliable_count += 1;
        }
        entry.reliable_udp.as_mut()
    }

    /// Disconnect a peer the simulation removed and ignore its address briefly.
    pub fn kick(
        &mut self,
        peer_id: &PeerId,
        bus: &Bus,
        poller: Option<&mut MioPoller>,
        now_ms: u64,
    ) {
        let Some(&key) = self.peer_keys.get(peer_id) else {
            return;
        };
        self.banned
            .insert(peer_id.clone(), now_ms.saturating_add(KICK_BAN_MS));
        self.evict_peer(key, bus, poller);
    }

    pub fn evict_peer(&mut self, key: PeerKey, bus: &Bus, poller: Option<&mut MioPoller>) {
        let Some(mut entry) = self.peers.remove(key) else {
            return;
        };
        self.peer_keys.remove(&entry.peer_id);
        if entry.reliable_udp.is_some() {
            self.reliable_count = self.reliable_count.saturating_sub(1);
        }
        if entry.webrtc.is_some() {
            self.webrtc_count = self.webrtc_count.saturating_sub(1);
        }
        match entry.route {
            PeerRoute::Udp(addr) => {
                self.addr_peers.remove(&addr);
            }
            PeerRoute::Quic(handle) => {
                self.quic_handles.remove(&handle);
                self.quic_closing.push(handle);
            }
            PeerRoute::Ws => {
                if let Some(poller) = poller
                    && let Some(ref mut ws) = entry.ws
                    && let Some(stream) = ws.stream_mut()
                {
                    let _ = poller.deregister_source(stream);
                }
            }
            PeerRoute::WebRtc => {
                self.webrtc_addrs.retain(|_, k| *k != key);
                self.rtc_signals.retain(|_, k| *k != key);
            }
        }
        if matches!(entry.seat, SeatClaim::Reserved(_))
            && entry.bound_player.is_none()
            && entry.pending_bind.is_none()
            && let Some(room) = entry.room_override.take()
        {
            self.orphaned_reservations.push(room);
        }
        self.drop_in_sim(entry.peer_id, bus);
    }

    pub fn gc_expired(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
        bus: &Bus,
        mut poller: Option<&mut MioPoller>,
    ) {
        self.banned.retain(|_, until| *until > now_ms);
        if self.peers.is_empty() {
            return;
        }
        let mut expired: SmallVec<[PeerKey; 16]> = SmallVec::new();
        for (key, entry) in &self.peers {
            let limit = if entry.bound_player.is_some() {
                timeout_ms
            } else {
                timeout_ms.min(UNBOUND_IDLE_TIMEOUT_MS)
            };
            if now_ms.saturating_sub(entry.last_seen) >= limit {
                expired.push(key);
            }
        }
        for key in expired {
            self.evict_peer(key, bus, poller.as_deref_mut());
        }
    }
}

/// Resolve a seat token to its room: a fresh ticket, or the token of a player
/// inside their reconnection window.
pub(crate) fn claim_token(rooms: &RoomRegistry, token: &str) -> Option<(SmolStr, SeatClaim)> {
    let now_ms = engine_bus::clock::mono_ns() / 1_000_000;
    if let Ok(room) = rooms.claim_seat_ticket(token, now_ms) {
        return Some((room, SeatClaim::Reserved(token.into())));
    }
    rooms
        .claim_held_session(token, now_ms)
        .map(|room| (room, SeatClaim::Resume(token.into())))
}
