use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

use bytes::{BufMut, Bytes, BytesMut};
use engine_bus::{BindResult, Bus, FrameKind, OutFrame, PeerId, SeatClaim, SimCommand, Via};
use engine_manager::RoomRegistry;
use engine_net::{MioPoller, MioWsConn, QuicEngine, ReliableUdpState, WebRtcPeer};
use engine_webrtc_protocol::secure::{Accepted, SecureLink};
use engine_webrtc_protocol::{
    FragmentAssembler, HEARTBEAT_NONCE, Opcode, ReorderBuffer, encode_close, encode_frame,
};
use engine_webrtc_protocol::state::{encode_auth_error, tag};
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use slotmap::{Key, KeyData, SlotMap, new_key_type};
use smallvec::SmallVec;
use smol_str::SmolStr;
use tracing::debug;

use super::demux::PeerRoute;
use super::options::PumpOptions;
use super::pump::{push_decoded_input, push_decoded_input_bytes};

new_key_type! {
    pub struct PeerKey;
}

pub(crate) use engine_constants::server::{CLOSE_FAILED, CLOSE_GOING_AWAY};
use engine_constants::server::{
    CLOSE_KICKED, CLOSE_REFUSED, HANDSHAKE_TTL_MS, KICK_BAN_MS, MAX_QUEUED_MESSAGES,
    NET_MAX_HANDSHAKES as MAX_HANDSHAKES, PROBE_GIVE_UP_MS, REFUSED_RETRY_MS,
    RTT_REPORT_INTERVAL_MS, RTT_WINDOW, UNBOUND_IDLE_TIMEOUT_MS,
};

pub(crate) struct PeerEntry {
    pub peer_id: PeerId,
    pub route: PeerRoute,
    pub bound_player: Option<i64>,
    pub room_override: Option<SmolStr>,
    pub seat: SeatClaim,
    /// The address this connection counts against, if addresses are limited.
    pub address: Option<IpAddr>,
    /// Raw UDP only: the connection is encrypted.
    pub secure: Option<Box<SecureLink>>,
    /// WebSocket only: the handshake passed admission.
    pub ws_admitted: bool,
    /// The client said goodbye, so its seat is not held.
    pub leaving: bool,
    /// The client sends heartbeats, so silence means it is gone.
    pub heartbeats: bool,
    pub pending_bind: Option<oneshot::Receiver<BindResult>>,
    pub queued: VecDeque<(Via, Bytes)>,
    pub refused_until: u64,
    pub last_seen: u64,
    pub last_rtt_report: Option<u64>,
    /// When to sample the round trip next.
    pub next_probe_ms: u64,
    /// WebSocket only: when the latest ping was sent.
    pub probe_sent: Option<(u64, Instant)>,
    pub rtt: RttFilter,
    /// The view delay the client last reported to the simulation.
    pub view_delay_ms: Option<u16>,
    pub voice_window_start: u64,
    pub voice_in_window: u32,
    pub reliable_udp: Option<ReliableUdpState>,
    pub frag_assembler: Option<FragmentAssembler>,
    /// Raw UDP: reliable packets waiting for an earlier one.
    pub reorder: Option<Box<ReorderBuffer>>,
    pub webrtc: Option<WebRtcPeer>,
    pub ws: Option<MioWsConn>,
}

/// A peer's round trip: the lowest of its latest samples. A client that answers
/// late now and then, for instance only once per frame, or that stalls its
/// replies for a moment to be rewound further, does not raise it. A link that
/// really became slower shows after [`RTT_WINDOW`] samples.
#[derive(Debug, Clone, Default)]
pub(crate) struct RttFilter {
    samples: [f32; RTT_WINDOW],
    count: usize,
    next: usize,
    /// Smoothed difference between consecutive samples.
    pub jitter_ms: f32,
}

impl RttFilter {
    pub fn add(&mut self, sample_ms: f32) {
        if self.count > 0 {
            let previous = self.samples[(self.next + RTT_WINDOW - 1) % RTT_WINDOW];
            let change = (sample_ms - previous).abs();
            self.jitter_ms = if self.count == 1 {
                change
            } else {
                0.75 * self.jitter_ms + 0.25 * change
            };
        }
        self.samples[self.next] = sample_ms;
        self.next = (self.next + 1) % RTT_WINDOW;
        self.count = (self.count + 1).min(RTT_WINDOW);
    }

    pub fn rtt_ms(&self) -> Option<f32> {
        self.samples[..self.count].iter().copied().reduce(f32::min)
    }
}

/// An encrypted UDP client that has been answered but not heard from again.
pub(crate) struct Handshake {
    pub accepted: Accepted,
    pub expires_ms: u64,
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
    /// `DropPeer` / `LeavePeer` commands that did not fit into the command queue yet.
    pending_drops: VecDeque<(PeerId, bool)>,
    pub banned: FxHashMap<PeerId, u64>,
    pub quic_closing: Vec<ConnectionHandle>,
    /// Peers that sent a goodbye frame and await removal.
    pub departing: Vec<PeerKey>,
    /// Close notices still to be sent to raw UDP peers, ready for the wire.
    pub farewells: Vec<(SocketAddr, Bytes)>,
    pub handshakes: FxHashMap<SocketAddr, Handshake>,
    /// Rooms whose claimed reservation will never be turned into a seat.
    pub orphaned_reservations: Vec<SmolStr>,
    next_connection: u64,
    next_probe: u64,
    /// Connections held by each limited address.
    addresses: FxHashMap<IpAddr, u32>,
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
            departing: Vec::new(),
            farewells: Vec::new(),
            handshakes: FxHashMap::default(),
            orphaned_reservations: Vec::new(),
            next_connection: 0,
            next_probe: 0,
            addresses: FxHashMap::default(),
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

    /// Whether another connection from `address` is within its limit.
    pub fn may_connect(&self, address: IpAddr) -> bool {
        let limit = self.options.limits.connections_per_ip;
        limit == 0
            || self
                .options
                .limits
                .counted_address(address)
                .and_then(|counted| self.addresses.get(&counted))
                .is_none_or(|&held| held < limit)
    }

    /// Count a new peer against its address, until it is evicted.
    pub fn count_address(&mut self, key: PeerKey, address: IpAddr) {
        let Some(counted) = self.options.limits.counted_address(address) else {
            return;
        };
        let Some(entry) = self.peers.get_mut(key) else {
            return;
        };
        if entry.address.is_none() {
            entry.address = Some(counted);
            *self.addresses.entry(counted).or_default() += 1;
        }
    }

    fn release_address(&mut self, address: IpAddr) {
        if let Some(held) = self.addresses.get_mut(&address) {
            *held -= 1;
            if *held == 0 {
                self.addresses.remove(&address);
            }
        }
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
            address: None,
            secure: None,
            ws_admitted: false,
            leaving: false,
            heartbeats: false,
            pending_bind: None,
            queued: VecDeque::new(),
            refused_until: 0,
            last_seen: now_ms,
            last_rtt_report: None,
            next_probe_ms: 0,
            probe_sent: None,
            rtt: RttFilter::default(),
            view_delay_ms: None,
            voice_window_start: 0,
            voice_in_window: 0,
            reliable_udp: None,
            frag_assembler: None,
            reorder: None,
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

    /// Forward a complete client message preserving [`Bytes`] ownership zero-copy.
    pub fn deliver_bytes(
        &mut self,
        key: PeerKey,
        bus: &Bus,
        default_room: &str,
        via: Via,
        raw: Bytes,
        now_ms: u64,
    ) {
        if let Some(pid) = self.ensure_bound(key, bus, default_room, now_ms) {
            push_decoded_input_bytes(bus, self, key, pid, via, raw);
            return;
        }
        let require_ticket = self.options.require_seat_ticket;
        if let Some(entry) = self.peers.get_mut(key)
            && entry.pending_bind.is_some()
            && !(require_ticket && entry.seat == SeatClaim::Open)
            && entry.queued.len() < MAX_QUEUED_MESSAGES
        {
            entry.queued.push_back((via, raw));
        }
    }

    /// Collect bind answers. Returns WebSocket peers the simulation refused.
    pub fn poll_bindings(&mut self, bus: &Bus, now_ms: u64) -> SmallVec<[PeerKey; 4]> {
        let mut refused = SmallVec::new();
        if self.pending.is_empty() {
            return refused;
        }
        let tick_rate = self.options.tick_rate;
        let waiting = std::mem::take(&mut self.pending);
        for key in waiting {
            let Some(entry) = self.peers.get_mut(key) else {
                continue;
            };
            let Some(rx) = entry.pending_bind.as_ref() else {
                continue;
            };
            match rx.try_recv() {
                Ok(BindResult::Bound(pid)) if pid > 0 => {
                    entry.pending_bind = None;
                    entry.bound_player = Some(pid);
                    // Tell WebSocket clients, and datagram clients that joined with a
                    // token, that they are in and which player they are.
                    if matches!(entry.route, PeerRoute::Ws) || entry.seat != SeatClaim::Open {
                        let mut joined = Vec::with_capacity(7);
                        joined.put_u8(tag::JOINED);
                        joined.put_i32_le(pid as i32);
                        joined.put_u16_le(tick_rate);
                        bus.send_delta(OutFrame {
                            peer_id: entry.peer_id.clone(),
                            kind: FrameKind::Reliable,
                            bytes: Bytes::from(joined),
                        });
                    }
                    for (via, raw) in std::mem::take(&mut entry.queued) {
                        push_decoded_input_bytes(bus, self, key, pid, via, raw);
                    }
                }
                Err(oneshot::TryRecvError::Empty) => self.pending.push(key),
                other => {
                    let auth_err = match other {
                        Ok(BindResult::Refused(err)) => err,
                        _ => None,
                    };
                    entry.pending_bind = None;
                    entry.queued.clear();
                    entry.refused_until = now_ms.saturating_add(REFUSED_RETRY_MS);
                    let tell = matches!(entry.route, PeerRoute::Udp(_))
                        && entry.seat != SeatClaim::Open;
                    let is_ws = matches!(entry.route, PeerRoute::Ws);
                    let is_datagram_ctrl =
                        matches!(entry.route, PeerRoute::WebRtc | PeerRoute::Quic(_));
                    let peer_id = entry.peer_id.clone();
                    let udp_addr = match entry.route {
                        PeerRoute::Udp(addr) => Some(addr),
                        _ => None,
                    };
                    // The ticket is spent; a retry competes for an open seat.
                    entry.seat = SeatClaim::Open;
                    if is_ws {
                        if let Some(ref mut ws) = entry.ws {
                            if let Some(ref err) = auth_err {
                                let payload = encode_auth_error(err.code, &err.message);
                                let _ = ws.send_binary(Bytes::from(payload));
                            }
                            ws.close(CLOSE_REFUSED);
                        }
                        refused.push(key);
                    } else if tell && let Some(addr) = udp_addr {
                        if let Some(ref err) = auth_err {
                            let payload = encode_auth_error(err.code, &err.message);
                            let pkt = encode_frame(
                                Opcode::Delta,
                                0,
                                0,
                                0,
                                &payload,
                                &mut BytesMut::new(),
                            );
                            if let Some(sealed) = self.sealed(key, pkt) {
                                self.farewells.push((addr, sealed));
                            }
                        }
                        self.notify(key, CLOSE_REFUSED);
                    } else if is_datagram_ctrl && let Some(ref err) = auth_err {
                        let payload = encode_auth_error(err.code, &err.message);
                        bus.send_delta(OutFrame {
                            peer_id,
                            kind: FrameKind::Reliable,
                            bytes: Bytes::from(payload),
                        });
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
            self.drop_in_sim(peer_id, false, bus);
        }
        if let Some(entry) = self.peers.get_mut(key) {
            entry.room_override = Some(room);
            entry.seat = seat;
            entry.refused_until = 0;
        }
        self.ensure_bound(key, bus, default_room, now_ms);
        true
    }

    fn drop_in_sim(&mut self, peer_id: PeerId, leaving: bool, bus: &Bus) {
        self.pending_drops.push_back((peer_id, leaving));
        self.flush_drops(bus);
    }

    /// Deliver queued `DropPeer` commands in order.
    pub fn flush_drops(&mut self, bus: &Bus) {
        while let Some((peer_id, leaving)) = self.pending_drops.front() {
            let peer_id = peer_id.clone();
            let command = if *leaving {
                SimCommand::LeavePeer { peer_id }
            } else {
                SimCommand::DropPeer { peer_id }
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
        if let Some(ws) = self.peers.get_mut(key).and_then(|e| e.ws.as_mut()) {
            ws.close(CLOSE_KICKED);
        }
        self.notify(key, CLOSE_KICKED);
        self.evict_peer(key, bus, poller);
    }

    /// Tell a raw UDP peer why it is being dropped.
    pub fn notify(&mut self, key: PeerKey, code: u16) {
        let Some(PeerRoute::Udp(addr)) = self.peers.get(key).map(|e| e.route) else {
            return;
        };
        let notice = encode_close(code, &mut BytesMut::new());
        if let Some(notice) = self.sealed(key, notice) {
            self.farewells.push((addr, notice));
        }
    }

    /// `frame` as it goes to this raw UDP peer: sealed if the connection is
    /// encrypted.
    pub fn sealed(&mut self, key: PeerKey, frame: Bytes) -> Option<Bytes> {
        match self.peers.get_mut(key)?.secure.as_mut() {
            Some(link) => link.seal(&frame).map(Bytes::from),
            None => Some(frame),
        }
    }

    /// Remember an answered handshake until the client's first packet.
    pub fn await_client(&mut self, remote: SocketAddr, accepted: Accepted, now_ms: u64) {
        if self.handshakes.len() >= MAX_HANDSHAKES && !self.handshakes.contains_key(&remote) {
            self.handshakes.retain(|_, h| h.expires_ms > now_ms);
            if self.handshakes.len() >= MAX_HANDSHAKES {
                return;
            }
        }
        let expires_ms = now_ms.saturating_add(HANDSHAKE_TTL_MS);
        self.handshakes.insert(
            remote,
            Handshake {
                accepted,
                expires_ms,
            },
        );
    }

    pub fn evict_peer(&mut self, key: PeerKey, bus: &Bus, poller: Option<&mut MioPoller>) {
        let Some(mut entry) = self.peers.remove(key) else {
            return;
        };
        self.peer_keys.remove(&entry.peer_id);
        if let Some(address) = entry.address {
            self.release_address(address);
        }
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
        self.drop_in_sim(entry.peer_id, entry.leaving, bus);
    }

    /// Take a round-trip sample from each seated peer about every `every_ms`: ping
    /// WebSocket peers (which also keeps quiet ones seated), send raw UDP peers
    /// something to acknowledge, and ask the QUIC stack. WebRTC samples arrive
    /// with its statistics. Returns peers with unsent WebSocket output.
    pub fn probe_peers(
        &mut self,
        now_ms: u64,
        every_ms: u64,
        bus: &Bus,
        mut quic: Option<&mut QuicEngine>,
    ) -> SmallVec<[PeerKey; 4]> {
        let mut unflushed = SmallVec::new();
        let mut quic_samples: SmallVec<[(PeerKey, f32); 4]> = SmallVec::new();
        for (key, entry) in &mut self.peers {
            if entry.bound_player.is_none() || now_ms < entry.next_probe_ms {
                continue;
            }
            if let Some(ws) = entry.ws.as_mut()
                && ws.is_probing()
                && entry
                    .probe_sent
                    .is_some_and(|(at, _)| now_ms.saturating_sub(at) < PROBE_GIVE_UP_MS)
            {
                continue;
            }
            self.next_probe += 1;
            // Uneven spacing, so samples do not lock to a client's frame rate.
            let spread = every_ms / 5 + 1;
            let gap = every_ms - every_ms / 10 + (self.next_probe * 37) % spread;
            entry.next_probe_ms = now_ms.saturating_add(gap);
            match entry.route {
                PeerRoute::Ws => {
                    let Some(ws) = entry.ws.as_mut() else {
                        continue;
                    };
                    entry.probe_sent = Some((now_ms, Instant::now()));
                    ws.probe(self.next_probe);
                    if ws.has_pending_write() {
                        unflushed.push(key);
                    }
                }
                // Only clients known to answer: the packet must be acknowledged.
                PeerRoute::Udp(_) if entry.heartbeats || entry.rtt.rtt_ms().is_some() => {
                    // A heartbeat reply nobody asked for, which clients ignore.
                    let mut probe = Vec::with_capacity(5);
                    probe.put_u8(tag::PONG);
                    probe.put_u32_le(HEARTBEAT_NONCE);
                    bus.send_delta(OutFrame {
                        peer_id: entry.peer_id.clone(),
                        kind: FrameKind::Reliable,
                        bytes: Bytes::from(probe),
                    });
                }
                PeerRoute::Quic(handle) => {
                    if let Some(rtt) = quic.as_mut().and_then(|q| q.probe(handle)) {
                        quic_samples.push((key, rtt.as_secs_f32() * 1_000.0));
                    }
                }
                PeerRoute::Udp(_) | PeerRoute::WebRtc => {}
            }
        }
        for (key, sample_ms) in quic_samples {
            self.record_rtt(key, sample_ms, bus, now_ms);
        }
        unflushed
    }

    /// Pass on how far behind a client says it draws, when that changes.
    pub fn report_view_delay(&mut self, key: PeerKey, delay_ms: u16, bus: &Bus) {
        let Some(entry) = self.peers.get_mut(key) else {
            return;
        };
        if entry.bound_player.is_none() || entry.view_delay_ms == Some(delay_ms) {
            return;
        }
        let report = SimCommand::PeerViewDelay {
            peer_id: entry.peer_id.clone(),
            delay_ms,
        };
        if bus.commands.tx.try_send(report).is_ok() {
            entry.view_delay_ms = Some(delay_ms);
        }
    }

    /// Take in the answer to a WebSocket ping, if one arrived.
    pub fn measure_websocket(&mut self, key: PeerKey, bus: &Bus, now_ms: u64) {
        let Some(entry) = self.peers.get_mut(key) else {
            return;
        };
        let answered = entry.ws.as_mut().is_some_and(|ws| ws.take_probe_reply());
        let Some((_, sent)) = entry.probe_sent.filter(|_| answered) else {
            return;
        };
        let sample_ms = sent.elapsed().as_secs_f32() * 1_000.0;
        self.record_rtt(key, sample_ms, bus, now_ms);
    }

    /// Add a round-trip sample and tell the simulation, whose lag compensation
    /// depends on it.
    pub fn record_rtt(&mut self, key: PeerKey, sample_ms: f32, bus: &Bus, now_ms: u64) {
        let Some(entry) = self.peers.get_mut(key) else {
            return;
        };
        entry.rtt.add(sample_ms);
        let recently = entry
            .last_rtt_report
            .is_some_and(|at| now_ms.saturating_sub(at) < RTT_REPORT_INTERVAL_MS);
        if entry.bound_player.is_none() || recently {
            return;
        }
        let Some(rtt_ms) = entry.rtt.rtt_ms() else {
            return;
        };
        let report = SimCommand::PeerRtt {
            peer_id: entry.peer_id.clone(),
            rtt_ms,
            jitter_ms: entry.rtt.jitter_ms,
        };
        if bus.commands.tx.try_send(report).is_ok() {
            entry.last_rtt_report = Some(now_ms);
        }
    }

    pub fn gc_expired(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
        bus: &Bus,
        mut poller: Option<&mut MioPoller>,
    ) {
        self.banned.retain(|_, until| *until > now_ms);
        self.handshakes.retain(|_, h| h.expires_ms > now_ms);
        if self.peers.is_empty() {
            return;
        }
        let mut expired: SmallVec<[PeerKey; 16]> = SmallVec::new();
        for (key, entry) in &self.peers {
            let limit = if entry.bound_player.is_some() {
                if entry.heartbeats {
                    timeout_ms.min(self.options.heartbeat_idle_ms)
                } else {
                    timeout_ms
                }
            } else {
                timeout_ms.min(UNBOUND_IDLE_TIMEOUT_MS)
            };
            if now_ms.saturating_sub(entry.last_seen) >= limit {
                expired.push(key);
            }
        }
        for key in expired {
            // A client that is only stalled learns that it has to join again.
            if self.peers.get(key).is_some_and(|e| e.bound_player.is_some()) {
                self.notify(key, CLOSE_GOING_AWAY);
            }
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
