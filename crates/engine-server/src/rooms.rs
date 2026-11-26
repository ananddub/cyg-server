//! Built-in native rooms (`"relay"`, `"queue"`, `"lobby"`) available to all games without WASM.

use bytes::Bytes;
use engine_bus::{Bus, FrameKind, OutFrame, PeerId};
use engine_manager::RoomRegistry;

#[derive(Debug)]
pub enum BuiltinRoom {
    Relay,
    Queue {
        max_players: usize,
        max_wait_ticks: u64,
        waiting: Vec<(PeerId, u64)>,
    },
    Lobby,
}

impl BuiltinRoom {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "relay" => Some(Self::Relay),
            "queue" => Some(Self::Queue {
                max_players: 2,
                max_wait_ticks: 1280,
                waiting: Vec::new(),
            }),
            "lobby" => Some(Self::Lobby),
            _ => None,
        }
    }

    pub fn on_join(&mut self, bus: &Bus, rooms: &RoomRegistry, peer_id: &PeerId, tick: u64) {
        match self {
            Self::Relay => {}
            Self::Queue { waiting, .. } => {
                if !waiting.iter().any(|(p, _)| p == peer_id) {
                    waiting.push((peer_id.clone(), tick));
                }
            }
            Self::Lobby => {
                let count = rooms.room_count() as u32;
                let mut payload = Vec::with_capacity(5);
                payload.push(0x01); // TAG_STATE
                payload.extend_from_slice(&count.to_le_bytes());
                let _ = bus.deltas.tx.try_send(OutFrame {
                    peer_id: peer_id.clone(),
                    kind: FrameKind::Reliable,
                    bytes: Bytes::from(payload),
                });
            }
        }
    }

    pub fn on_input(
        &self,
        bus: &Bus,
        sender: &PeerId,
        room_peers: &[PeerId],
        payload: &[u8],
    ) {
        if matches!(self, Self::Relay) {
            let shared = Bytes::copy_from_slice(payload);
            for peer in room_peers {
                if peer != sender {
                    let _ = bus.deltas.tx.try_send(OutFrame {
                        peer_id: peer.clone(),
                        kind: FrameKind::Unreliable,
                        bytes: shared.clone(),
                    });
                }
            }
        }
    }

    pub fn on_leave(&mut self, peer_id: &PeerId) {
        if let Self::Queue { waiting, .. } = self
            && let Some(pos) = waiting.iter().position(|(p, _)| p == peer_id)
        {
            waiting.remove(pos);
        }
    }

    pub fn on_tick(&mut self, bus: &Bus, tick: u64) {
        if let Self::Queue {
            max_players,
            max_wait_ticks,
            waiting,
        } = self
        {
            while waiting.len() >= *max_players {
                emit_match_ready(bus, waiting.drain(..*max_players).map(|(p, _)| p));
            }
            if !waiting.is_empty() && tick.saturating_sub(waiting[0].1) >= *max_wait_ticks {
                emit_match_ready(bus, waiting.drain(..).map(|(p, _)| p));
            }
        }
    }
}

fn emit_match_ready(bus: &Bus, peers: impl Iterator<Item = PeerId>) {
    let peers: smallvec::SmallVec<[PeerId; 8]> = peers.collect();
    if peers.is_empty() {
        return;
    }
    let mut msg = Vec::with_capacity(17);
    msg.extend_from_slice(b"\x02\x0b\x00match_ready"); // TAG_MESSAGE ("match_ready")
    msg.extend_from_slice(&(peers.len() as u32).to_le_bytes());
    let shared = Bytes::from(msg);
    for peer in peers {
        let _ = bus.deltas.tx.try_send(OutFrame {
            peer_id: peer,
            kind: FrameKind::Reliable,
            bytes: shared.clone(),
        });
    }
}
