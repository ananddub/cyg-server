//! Concurrent peer session registry (`scc::HashMap`) with O(1) addr <-> peer lookup.

use std::net::SocketAddr;

use engine_bus::PeerId;
use engine_config::Lane;

#[derive(Debug, Clone)]
pub struct PeerSession {
    pub peer_id: PeerId,
    pub addr: SocketAddr,
    pub lane: Lane,
    pub last_seen_ms: u64,
    pub tx_seq: u16,
    pub rx_seq: u16,
}

/// Concurrent peer registry with bidirectional `PeerId <-> SocketAddr` indexing.
#[derive(Default)]
pub struct PeerRegistry {
    by_id: scc::HashMap<PeerId, PeerSession>,
    by_addr: scc::HashMap<SocketAddr, PeerId>,
}

impl PeerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn upsert(&self, peer_id: PeerId, addr: SocketAddr, lane: Lane, now_ms: u64) {
        let session = PeerSession {
            peer_id: peer_id.clone(),
            addr,
            lane,
            last_seen_ms: now_ms,
            tx_seq: 0,
            rx_seq: 0,
        };
        let _ = self.by_addr.upsert_async(addr, peer_id.clone()).await;
        let _ = self.by_id.upsert_async(peer_id, session).await;
    }

    pub async fn touch(&self, peer_id: &str, now_ms: u64) {
        if let Some(mut entry) = self.by_id.get_async(peer_id).await {
            entry.last_seen_ms = now_ms;
        }
    }

    pub async fn get_by_addr(&self, addr: &SocketAddr) -> Option<PeerId> {
        self.by_addr.get_async(addr).await.map(|e| e.clone())
    }

    pub async fn get(&self, peer_id: &str) -> Option<PeerSession> {
        self.by_id.get_async(peer_id).await.map(|e| e.clone())
    }

    pub async fn remove(&self, peer_id: &str) -> Option<PeerSession> {
        let (_, session) = self.by_id.remove_async(peer_id).await?;
        self.by_addr.remove_async(&session.addr).await;
        Some(session)
    }

    /// Prune peers that have not sent packets within `idle_ms` and return their IDs.
    pub async fn prune_idle(&self, now_ms: u64, idle_ms: u64) -> Vec<PeerId> {
        let mut stale = Vec::new();
        self.by_id
            .iter_async(|k, v| {
                if now_ms.saturating_sub(v.last_seen_ms) > idle_ms {
                    stale.push(k.clone());
                }
                true
            })
            .await;

        for id in &stale {
            self.remove(id.as_str()).await;
        }
        stale
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}
