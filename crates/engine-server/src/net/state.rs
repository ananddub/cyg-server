use std::net::SocketAddr;

use engine_bus::{Bus, PeerId, SimCommand};
use engine_net::{MioPoller, MioWsConn, ReliableUdpState, WS_PEER_TOKEN_BASE, WebRtcPeer};
use engine_webrtc_protocol::FragmentAssembler;
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use slotmap::{SlotMap, new_key_type};
use smallvec::SmallVec;
use smol_str::SmolStr;

use super::demux::PeerRoute;

new_key_type! {
    pub struct PeerKey;
}

pub(crate) struct PeerEntry {
    pub peer_id: PeerId,
    pub route: PeerRoute,
    pub bound_player: Option<i64>,
    pub room_override: Option<SmolStr>,
    pub last_seen: u64,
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
    pub ws_tokens: FxHashMap<usize, PeerKey>,
    pub ws_next_token: usize,
    pub webrtc_count: usize,
    pub reliable_count: usize,
}

impl NetState {
    pub fn new() -> Self {
        Self {
            peers: SlotMap::with_key(),
            peer_keys: FxHashMap::default(),
            addr_peers: FxHashMap::default(),
            webrtc_addrs: FxHashMap::default(),
            quic_handles: FxHashMap::default(),
            ws_tokens: FxHashMap::default(),
            ws_next_token: WS_PEER_TOKEN_BASE,
            webrtc_count: 0,
            reliable_count: 0,
        }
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
            last_seen: now_ms,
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
            PeerRoute::Ws(tok) => {
                self.ws_tokens.insert(tok, key);
            }
            PeerRoute::WebRtc => {}
        }
        key
    }

    pub fn alloc_ws_token(&mut self) -> usize {
        let tok = self.ws_next_token;
        self.ws_next_token = self.ws_next_token.wrapping_add(1).max(WS_PEER_TOKEN_BASE);
        tok
    }

    #[inline]
    pub fn ensure_bound(&mut self, key: PeerKey, bus: &Bus, default_room: &str) -> Option<i64> {
        let entry = self.peers.get_mut(key)?;
        if let Some(pid) = entry.bound_player {
            return Some(pid);
        }
        let room = entry
            .room_override
            .as_deref()
            .unwrap_or(default_room);
        let (tx, rx) = oneshot::channel();
        if bus
            .commands
            .tx
            .try_send(SimCommand::BindPeer {
                peer_id: entry.peer_id.clone(),
                room: room.into(),
                reply: tx,
            })
            .is_err()
        {
            return None;
        }
        let pid = rx.recv_timeout(std::time::Duration::from_millis(25)).ok()?;
        if pid > 0 {
            entry.bound_player = Some(pid);
            Some(pid)
        } else {
            None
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
            }
            PeerRoute::Ws(tok) => {
                self.ws_tokens.remove(&tok);
                if let Some(poller) = poller
                    && let Some(ref mut ws) = entry.ws
                    && let Some(stream) = ws.stream_mut()
                {
                    let _ = poller.deregister_source(stream);
                }
            }
            PeerRoute::WebRtc => {
                if !self.webrtc_addrs.is_empty() {
                    self.webrtc_addrs.retain(|_, k| *k != key);
                }
            }
        }
        let _ = bus.commands.tx.try_send(SimCommand::DropPeer {
            peer_id: entry.peer_id,
        });
    }

    pub fn gc_expired(
        &mut self,
        now_ms: u64,
        timeout_ms: u64,
        bus: &Bus,
        mut poller: Option<&mut MioPoller>,
    ) {
        if self.peers.is_empty() {
            return;
        }
        let mut expired: SmallVec<[PeerKey; 16]> = SmallVec::new();
        for (key, entry) in &self.peers {
            if now_ms.saturating_sub(entry.last_seen) >= timeout_ms {
                expired.push(key);
            }
        }
        for key in expired {
            self.evict_peer(key, bus, poller.as_deref_mut());
        }
    }
}
