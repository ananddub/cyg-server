use std::net::SocketAddr;

use engine_bus::{Bus, PeerId, SimCommand};
use engine_net::{ReliableUdpState, WebRtcPeer};
use engine_webrtc_protocol::FragmentAssembler;
use quinn_proto::ConnectionHandle;
use rustc_hash::FxHashMap;
use slotmap::{SlotMap, new_key_type};
use smallvec::SmallVec;

use super::demux::PeerRoute;

new_key_type! {
    pub struct PeerKey;
}

pub(crate) struct PeerEntry {
    pub peer_id: PeerId,
    pub route: PeerRoute,
    pub bound_player: Option<i64>,
    pub last_seen: u64,
    pub reliable_udp: Option<ReliableUdpState>,
    pub frag_assembler: Option<FragmentAssembler>,
    pub webrtc: Option<WebRtcPeer>,
}

pub(crate) struct NetState {
    pub peers: SlotMap<PeerKey, PeerEntry>,
    pub peer_keys: FxHashMap<PeerId, PeerKey>,
    pub addr_peers: FxHashMap<SocketAddr, PeerKey>,
    pub webrtc_addrs: FxHashMap<SocketAddr, PeerKey>,
    pub quic_handles: FxHashMap<ConnectionHandle, PeerKey>,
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
            last_seen: now_ms,
            reliable_udp: None,
            frag_assembler: None,
            webrtc: None,
        });
        self.peer_keys.insert(peer_id, key);
        match route {
            PeerRoute::Udp(addr) => {
                self.addr_peers.insert(addr, key);
            }
            PeerRoute::Quic(handle) => {
                self.quic_handles.insert(handle, key);
            }
            PeerRoute::WebRtc => {}
        }
        key
    }

    #[inline]
    pub fn ensure_bound(&mut self, key: PeerKey, bus: &Bus, room: &str) -> Option<i64> {
        let entry = self.peers.get_mut(key)?;
        if let Some(pid) = entry.bound_player {
            return Some(pid);
        }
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

    pub fn evict_peer(&mut self, key: PeerKey, bus: &Bus) {
        let Some(entry) = self.peers.remove(key) else {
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

    pub fn gc_expired(&mut self, now_ms: u64, timeout_ms: u64, bus: &Bus) {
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
            self.evict_peer(key, bus);
        }
    }
}
