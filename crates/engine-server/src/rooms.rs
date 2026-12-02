//! Built-in native rooms (`"relay"`, `"queue"`, `"lobby"`) available to all games without WASM.

use std::sync::Arc;

use bytes::{BufMut, Bytes};
use engine_bus::clock::mono_ns;
use engine_bus::{Bus, FrameKind, OutFrame, PeerId};
use engine_config::RoomVariantDef;
use engine_manager::{RoomRegistry, is_valid_room_name, random_room_id};
use engine_webrtc_protocol::secure::UdpSecret;
use engine_webrtc_protocol::state::tag;
use serde_json::Value;
use tracing::warn;

use crate::matchmake::RoomListing;

use engine_constants::server::{
    DEFAULT_GROUP_SIZE, DEFAULT_MATCH_ROOM, DEFAULT_MAX_WAIT_TICKS, MATCH_SEAT_TTL_MS,
};

/// A queued player.
#[derive(Debug)]
pub struct Waiting {
    pub peer: PeerId,
    pub since_tick: u64,
    /// Join data (options and identity) carried over into the match seat.
    pub data: Option<Arc<str>>,
}

#[derive(Debug)]
pub enum BuiltinRoom {
    Relay,
    /// Groups players and hands each a seat in a new room of type `match_room`.
    Queue {
        max_players: usize,
        max_wait_ticks: u64,
        match_room: String,
        waiting: Vec<Waiting>,
    },
    Lobby,
}

impl BuiltinRoom {
    pub fn from_name(name: &str) -> Option<Self> {
        Self::create(name, None)
    }

    /// Build the room of type `kind`, tuned by its `[rooms.<kind>]` settings:
    /// `max_clients` (queue group size) and the options `match_room` and
    /// `max_wait_ticks`.
    pub fn create(kind: &str, def: Option<&RoomVariantDef>) -> Option<Self> {
        match kind {
            "relay" => Some(Self::Relay),
            "queue" => {
                let option = |key: &str| def.and_then(|d| d.options.get(key));
                Some(Self::Queue {
                    max_players: def
                        .and_then(|d| d.max_clients)
                        .map_or(DEFAULT_GROUP_SIZE, |n| n.max(1) as usize),
                    max_wait_ticks: option("max_wait_ticks")
                        .and_then(Value::as_u64)
                        .unwrap_or(DEFAULT_MAX_WAIT_TICKS),
                    match_room: option("match_room")
                        .and_then(Value::as_str)
                        .filter(|name| is_valid_room_name(name))
                        .unwrap_or(DEFAULT_MATCH_ROOM)
                        .to_string(),
                    waiting: Vec::new(),
                })
            }
            "lobby" => Some(Self::Lobby),
            _ => None,
        }
    }

    pub fn on_join(
        &mut self,
        bus: &Bus,
        rooms: &RoomRegistry,
        peer_id: &PeerId,
        tick: u64,
        data: Option<Arc<str>>,
    ) {
        match self {
            Self::Relay => {}
            Self::Queue { waiting, .. } => {
                if !waiting.iter().any(|w| &w.peer == peer_id) {
                    waiting.push(Waiting {
                        peer: peer_id.clone(),
                        since_tick: tick,
                        data,
                    });
                }
            }
            Self::Lobby => {
                let count = rooms.room_count() as u32;
                let mut payload = Vec::with_capacity(5);
                payload.put_u8(tag::STATE);
                payload.put_u32_le(count);
                send(bus, peer_id, Bytes::from(payload));
                let listings: Vec<RoomListing> = rooms
                    .list_rooms()
                    .iter()
                    .filter(|summary| summary.is_listed())
                    .map(RoomListing::from_summary)
                    .collect();
                if let Ok(json) = serde_json::to_vec(&listings) {
                    send(bus, peer_id, message("rooms", &json));
                }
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
            // Clients tag their inputs (`tag::INPUT`); peers get the input bytes themselves.
            let payload = payload.strip_prefix(&[tag::INPUT]).unwrap_or(payload);
            let shared = Bytes::copy_from_slice(payload);
            for peer in room_peers {
                if peer != sender {
                    bus.send_delta(OutFrame {
                        peer_id: peer.clone(),
                        kind: FrameKind::Unreliable,
                        bytes: shared.clone(),
                    });
                }
            }
        }
    }

    pub fn on_leave(&mut self, peer_id: &PeerId) {
        if let Self::Queue { waiting, .. } = self {
            waiting.retain(|w| &w.peer != peer_id);
        }
    }

    pub fn on_tick(
        &mut self,
        bus: &Bus,
        rooms: &RoomRegistry,
        udp_secret: Option<UdpSecret>,
        tick: u64,
    ) {
        let Self::Queue {
            max_players,
            max_wait_ticks,
            match_room,
            waiting,
        } = self
        else {
            return;
        };
        while waiting.len() >= *max_players {
            if !start_match(bus, rooms, udp_secret, match_room, &waiting[..*max_players]) {
                return;
            }
            waiting.drain(..*max_players);
        }
        let timed_out = waiting
            .first()
            .is_some_and(|w| tick.saturating_sub(w.since_tick) >= *max_wait_ticks);
        if timed_out && start_match(bus, rooms, udp_secret, match_room, waiting) {
            waiting.clear();
        }
    }
}

/// Create a room for `group` and send each member `match_ready` with a seat
/// reservation. Returns `false` (try again later) if no room can be created.
fn start_match(
    bus: &Bus,
    rooms: &RoomRegistry,
    udp_secret: Option<UdpSecret>,
    kind: &str,
    group: &[Waiting],
) -> bool {
    let now_ms = mono_ns() / 1_000_000;
    let created = random_room_id(kind).and_then(|room_id| {
        rooms
            .create_room(room_id.clone(), kind, group.len() as u32, false, now_ms)
            .map(|()| room_id)
    });
    let room_id = match created {
        Ok(room_id) => room_id,
        Err(err) => {
            warn!(%err, "queue could not create a match room");
            return false;
        }
    };
    for member in group {
        let Ok(ticket) = rooms.reserve_seat_ticket_with(
            &room_id,
            now_ms,
            MATCH_SEAT_TTL_MS,
            member.data.clone(),
        ) else {
            continue;
        };
        let mut seat = serde_json::json!({
            "roomId": room_id.as_str(),
            "roomType": kind,
            "wsPath": format!("/ws/{room_id}"),
            "seatToken": ticket.token.as_str(),
        });
        if let Some(credential) = udp_secret.and_then(|s| s.issue(&ticket.token)) {
            seat["udpCredential"] = credential.into();
        }
        send(
            bus,
            &member.peer,
            message("match_ready", seat.to_string().as_bytes()),
        );
    }
    true
}

/// A named server message: `[0x02][kind len u16][kind][payload]`.
pub(crate) fn message(kind: &str, payload: &[u8]) -> Bytes {
    Bytes::from(cyg_wire::named_message(tag::MESSAGE, kind.as_bytes(), payload))
}

pub(crate) fn send(bus: &Bus, peer_id: &PeerId, bytes: Bytes) {
    bus.send_delta(OutFrame {
        peer_id: peer_id.clone(),
        kind: FrameKind::Reliable,
        bytes,
    });
}

#[cfg(test)]
mod message_tests {
    use super::*;

    #[test]
    fn message_frame_is_tag_len_kind_payload() {
        let m = message("match_ready", b"abc");
        assert_eq!(m[0], tag::MESSAGE);
        assert_eq!(u16::from_le_bytes([m[1], m[2]]) as usize, "match_ready".len());
        assert_eq!(&m[3..14], b"match_ready");
        assert_eq!(&m[14..], b"abc");
    }

    #[test]
    fn oversized_kind_does_not_corrupt_the_frame() {
        let kind = "k".repeat(70_000);
        let m = message(&kind, b"xyz");
        assert_eq!(u16::from_le_bytes([m[1], m[2]]), u16::MAX);
        assert_eq!(m.len(), 3 + u16::MAX as usize + 3);
        assert_eq!(&m[m.len() - 3..], b"xyz");
    }
}
