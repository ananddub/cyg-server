//! Lock-free/sharded concurrent WebRTC signaling hub backed by `scc::HashMap`.

use std::sync::OnceLock;

use tokio::sync::mpsc;

use crate::types::{
    MAX_ID_LEN, MAX_SIGNAL_PEERS, PeerId, RoomId, SERVER_SINK_CAPACITY, SignalError, SignalMsg,
};

#[derive(Default)]
pub struct SignalHub {
    peers: scc::HashMap<PeerId, mpsc::Sender<SignalMsg>>,
    rooms: scc::HashMap<RoomId, Vec<PeerId>>,
    server_sink: OnceLock<mpsc::Sender<SignalMsg>>,
}

impl SignalHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach a server-side receiver for signaling messages addressed to `"server"`.
    pub fn attach_server_sink(&self) -> mpsc::Receiver<SignalMsg> {
        let (tx, rx) = mpsc::channel(SERVER_SINK_CAPACITY);
        let _ = self.server_sink.set(tx);
        rx
    }

    /// Register a peer into `room` and return its bounded outbound signal receiver.
    pub async fn register(
        &self,
        peer_id: PeerId,
        room: RoomId,
        buffer: usize,
    ) -> Result<mpsc::Receiver<SignalMsg>, SignalError> {
        let valid = |id: &str| !id.is_empty() && id.len() <= MAX_ID_LEN;
        if !valid(&peer_id) || !valid(&room) || peer_id == "server" {
            return Err(SignalError::InvalidId);
        }
        if self.peers.len() >= MAX_SIGNAL_PEERS {
            return Err(SignalError::TooManyPeers);
        }
        let (tx, rx) = mpsc::channel(buffer.max(8));
        if self.peers.insert_async(peer_id.clone(), tx).await.is_err() {
            return Err(SignalError::PeerAlreadyExists(peer_id));
        }

        let mut entry = self.rooms.entry_async(room).await.or_insert_with(Vec::new);
        if !entry.contains(&peer_id) {
            entry.push(peer_id);
        }
        Ok(rx)
    }

    /// Remove a peer from both the peer table and its room roster.
    pub async fn unregister(&self, peer_id: &str, room: &str) {
        self.peers.remove_async(peer_id).await;
        if let Some(mut entry) = self.rooms.get_async(room).await {
            entry.retain(|id| id.as_str() != peer_id);
            if entry.is_empty() {
                drop(entry);
                self.rooms.remove_async(room).await;
            }
        }
    }

    /// Non-blocking forward of a signaling message to `target` (or `"server"` sink if attached).
    pub async fn send_to(&self, target: &str, msg: SignalMsg) -> Result<(), SignalError> {
        if target == "server"
            && let Some(sink) = self.server_sink.get()
        {
            let from = match &msg {
                SignalMsg::Offer { from, .. }
                | SignalMsg::Answer { from, .. }
                | SignalMsg::Ice { from, .. } => Some(from.as_str()),
                _ => None,
            };
            if let Some(sender) = from
                && sender != "server"
                && !self.peers.contains_async(sender).await
            {
                return Err(SignalError::PeerNotFound(PeerId::from(sender)));
            }
            return sink.try_send(msg).map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => {
                    SignalError::ChannelFull(PeerId::from(target))
                }
                mpsc::error::TrySendError::Closed(_) => {
                    SignalError::ChannelClosed(PeerId::from(target))
                }
            });
        }
        let Some(tx) = self.peers.get_async(target).await.map(|e| e.clone()) else {
            return Err(SignalError::PeerNotFound(PeerId::from(target)));
        };
        tx.try_send(msg).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => SignalError::ChannelFull(PeerId::from(target)),
            mpsc::error::TrySendError::Closed(_) => SignalError::ChannelClosed(PeerId::from(target)),
        })
    }

    /// Broadcast a signaling message to all peers in `room`, optionally excluding `exclude`.
    pub async fn broadcast_room(&self, room: &str, exclude: Option<&str>, msg: &SignalMsg) {
        let targets: Vec<PeerId> = match self.rooms.get_async(room).await {
            Some(list) => list
                .iter()
                .filter(|id| exclude.is_none_or(|ex| id.as_str() != ex))
                .cloned()
                .collect(),
            None => return,
        };
        for target in targets {
            let _ = self.send_to(target.as_str(), msg.clone()).await;
        }
    }

    /// Whether a client in `room` may signal `target`: the server, or a roommate.
    pub async fn may_signal(&self, room: &str, target: &str) -> bool {
        target == "server"
            || self
                .rooms
                .get_async(room)
                .await
                .is_some_and(|list| list.iter().any(|id| id.as_str() == target))
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    pub async fn room_peers(&self, room: &str) -> Vec<PeerId> {
        self.rooms
            .get_async(room)
            .await
            .map(|v| v.clone())
            .unwrap_or_default()
    }
}
