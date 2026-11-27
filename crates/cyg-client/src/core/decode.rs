//! Incoming packets and server payloads.

use engine_webrtc_protocol::{FrameFlags, decode_frame};
use smol_str::SmolStr;

use super::protocol::*;
use super::{ClientEvent, ClientState, FieldMeta};
use crate::clock::ServerClock;
use crate::session::HEARTBEAT_NONCE;

impl ClientState {
    /// Feed one framed datagram (UDP / DataChannel), reassembling fragments.
    pub fn feed_datagram(&mut self, packet: &[u8], now_ms: u64) {
        let Ok((hdr, body)) = decode_frame(packet) else {
            return;
        };
        match hdr.opcode {
            OPCODE_VOICE => self.feed_packet(packet),
            OPCODE_DELTA if hdr.frame_flags().contains(FrameFlags::FRAGMENTED) => {
                if let Ok(Some(full)) = self.fragments.push(body, now_ms) {
                    self.feed_payload(&full);
                }
            }
            OPCODE_DELTA => self.feed_payload(body),
            _ => {}
        }
    }

    /// Feed either a raw server payload (`[tag][body]`) or an 8-byte `OPCODE_DELTA` frame.
    pub fn feed_packet(&mut self, raw: &[u8]) {
        if raw.is_empty() {
            return;
        }
        if raw.len() >= 13 && raw[0] == OPCODE_VOICE {
            let body = &raw[8..];
            let gain = f32::from_le_bytes([body[0], body[1], body[2], body[3]]);
            let speaker_len = body[4] as usize;
            if body.len() >= 5 + speaker_len {
                let speaker = String::from_utf8_lossy(&body[5..5 + speaker_len]).into_owned();
                let payload = body[5 + speaker_len..].to_vec();
                self.push_event(ClientEvent::Voice {
                    speaker,
                    gain,
                    payload,
                });
            }
            return;
        }

        // The server writes flags 0 or RELIABLE and tick 0, which tells a framed
        // delta apart from a raw timed payload (whose tag is also 3).
        let framed = raw.len() >= 9
            && raw[0] == OPCODE_DELTA
            && raw[1] <= 1
            && raw[4..8] == [0; 4]
            && matches!(raw[8], TAG_STATE..=TAG_SCHEMA);
        let body = if framed { &raw[8..] } else { raw };
        self.feed_payload(body);
    }

    /// Decode a `[tag][body]` server payload.
    fn feed_payload(&mut self, body: &[u8]) {
        if body.is_empty() {
            return;
        }
        match body[0] {
            TAG_SCHEMA => {
                if let Ok(desc) = std::str::from_utf8(&body[1..]) {
                    self.apply_schema_descriptor(desc);
                }
            }
            TAG_MESSAGE => {
                if body.len() < 3 {
                    return;
                }
                let k_len = u16::from_le_bytes([body[1], body[2]]) as usize;
                if body.len() < 3 + k_len {
                    return;
                }
                let kind = String::from_utf8_lossy(&body[3..3 + k_len]).into_owned();
                let payload = body[3 + k_len..].to_vec();
                self.push_event(ClientEvent::Message { kind, payload });
            }
            TAG_STATE_TIMED => {
                if body.len() < 9 {
                    return;
                }
                let server_ms = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
                let input_seq = u32::from_le_bytes([body[5], body[6], body[7], body[8]]);
                let payload = body[9..].to_vec();
                if payload.len() >= 12 {
                    let sx = f32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    let sy = f32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
                    let sz = f32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]);
                    self.prediction.reconcile(input_seq, sx, sy, sz);
                }
                self.push_event(ClientEvent::Timed {
                    server_ms,
                    input_seq,
                    payload,
                });
            }
            TAG_STATE => {
                self.apply_state_delta(&body[1..]);
            }
            TAG_SYNC_END => {
                self.finish_resync();
                self.push_event(ClientEvent::SyncEnd);
            }
            TAG_PONG => {
                if let Some(nonce) = body.get(1..5).and_then(|b| b.try_into().ok()) {
                    let nonce = u32::from_le_bytes(nonce);
                    if ServerClock::owns(nonce) {
                        // The server appends its time to a four-byte ping.
                        if let Some(time) = body.get(5..9).and_then(|b| b.try_into().ok()) {
                            let now = self.local_ms();
                            self.clock.answered(nonce, u32::from_le_bytes(time), now);
                        }
                    } else if nonce != HEARTBEAT_NONCE {
                        self.push_event(ClientEvent::Pong { nonce });
                    }
                }
            }
            TAG_COMMAND_ACK => {
                let number = body.get(1..5).and_then(|b| b.try_into().ok());
                let tick = body.get(5..9).and_then(|b| b.try_into().ok());
                if let (Some(number), Some(tick)) = (number, tick) {
                    self.acknowledge_commands(u32::from_le_bytes(number), u32::from_le_bytes(tick));
                }
            }
            TAG_JOINED => {
                if let Some(id) = body.get(1..5).and_then(|b| b.try_into().ok()) {
                    // Rooms without synced state send no snapshot.
                    self.finish_resync();
                    // Older servers do not say.
                    self.tick_rate = body
                        .get(5..7)
                        .and_then(|b| b.try_into().ok())
                        .map(u16::from_le_bytes)
                        .filter(|&rate| rate > 0);
                    self.session.joined();
                    self.push_event(ClientEvent::Joined {
                        player_id: i32::from_le_bytes(id),
                    });
                }
            }
            _ => {}
        }
    }

    fn apply_schema_descriptor(&mut self, desc: &str) {
        self.fields.clear();
        for part in desc.split(',') {
            let mut it = part.split(':');
            let (Some(id_s), Some(kind_s), Some(name)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            if let (Ok(id), Ok(kind)) = (id_s.parse::<u8>(), kind_s.parse::<u8>()) {
                let name = SmolStr::new(name);
                self.fields.insert(id, FieldMeta { kind, name });
            }
        }
        // Field names may only be known now.
        self.mark_everything();
        self.push_event(ClientEvent::SchemaReady);
    }

    fn finish_resync(&mut self) {
        if let Some(tracker) = self.tracker.as_deref_mut() {
            tracker.resync_finished();
        }
    }
}
