//! Incoming packets and server payloads.

use bytes::Buf;
use engine_webrtc_protocol::state::decode_auth_error;
use engine_webrtc_protocol::{FrameFlags, decode_frame};
use smol_str::SmolStr;
use zerocopy::FromBytes;

use super::protocol::*;
use super::{ClientEvent, ClientState, FieldMeta};
use crate::clock::ServerClock;
use crate::session::HEARTBEAT_NONCE;

impl ClientState {
    /// Feed one framed datagram (UDP / DataChannel), reassembling fragments.
    pub fn feed_datagram(&mut self, packet: &[u8], now_ms: u64) {
        self.feed_datagram_on(packet, now_ms, false);
    }

    /// [`Self::feed_datagram`] for a transport that has a reliable path of its own (the
    /// WebRTC reliable data channel): `reliable_path` says the datagram came by it, since
    /// its frames are not flagged. What came reliably is ordered with the acknowledgements
    /// (see `reconcile`).
    pub fn feed_datagram_on(&mut self, packet: &[u8], now_ms: u64, reliable_path: bool) {
        let Ok((hdr, body)) = decode_frame(packet) else {
            return;
        };
        match hdr.opcode {
            OPCODE_VOICE => self.feed_packet(packet),
            OPCODE_DELTA if hdr.frame_flags().contains(FrameFlags::FRAGMENTED) => {
                self.ticks.reliable = Some(reliable_path || hdr.frame_flags().contains(FrameFlags::RELIABLE));
                if let Ok(Some(full)) = self.fragments.push(body, now_ms) {
                    self.feed_payload(&full);
                }
            }
            OPCODE_DELTA => {
                self.ticks.reliable = Some(reliable_path || hdr.frame_flags().contains(FrameFlags::RELIABLE));
                self.feed_payload(body);
            }
            _ => {}
        }
    }

    /// Feed either a raw server payload (`[tag][body]`) or an 8-byte `OPCODE_DELTA` frame.
    pub fn feed_packet(&mut self, raw: &[u8]) {
        if raw.is_empty() {
            return;
        }
        if raw.len() >= 13 && raw[0] == OPCODE_VOICE {
            let mut body = &raw[8..];
            let Ok(gain) = body.try_get_f32_le() else {
                return;
            };
            let Ok(speaker_len) = body.try_get_u8() else {
                return;
            };
            if let Some((spk, rest)) = body.split_at_checked(speaker_len as usize) {
                self.push_event(ClientEvent::Voice {
                    speaker: String::from_utf8_lossy(spk).into_owned(),
                    gain,
                    payload: rest.to_vec(),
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
        self.ticks.reliable = framed.then(|| raw[1] & 1 == 1);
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
                let mut b = &body[1..];
                let Ok(k_len) = b.try_get_u16_le() else {
                    return;
                };
                let Some((kind_bytes, rest)) = b.split_at_checked(k_len as usize) else {
                    return;
                };
                self.push_event(ClientEvent::Message {
                    kind: String::from_utf8_lossy(kind_bytes).into_owned(),
                    payload: rest.to_vec(),
                });
            }
            TAG_STATE_TIMED => {
                let Ok((hdr, rest)) = TimedHeaderWire::read_from_prefix(&body[1..]) else {
                    return;
                };
                if let Ok((pos, _)) = Vec3Wire::read_from_prefix(rest) {
                    self.prediction.reconcile(
                        hdr.input_seq.get(),
                        pos.x.get(),
                        pos.y.get(),
                        pos.z.get(),
                    );
                }
                self.push_event(ClientEvent::Timed {
                    server_ms: hdr.server_ms.get(),
                    input_seq: hdr.input_seq.get(),
                    payload: rest.to_vec(),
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
                let mut b = &body[1..];
                if let Ok(nonce) = b.try_get_u32_le() {
                    if ServerClock::owns(nonce) {
                        // The server appends its time to a four-byte ping.
                        if let Ok(time) = b.try_get_u32_le() {
                            let now = self.local_ms();
                            self.clock.answered(nonce, time, now);
                        }
                    } else if nonce != HEARTBEAT_NONCE {
                        self.push_event(ClientEvent::Pong { nonce });
                    }
                }
            }
            TAG_COMMAND_ACK => {
                if let Ok((ack, _)) = CommandAckWire::read_from_prefix(&body[1..]) {
                    self.acknowledge_commands(ack.number.get(), ack.tick.get());
                }
            }
            TAG_JOINED => {
                if let Ok((joined, rest)) = JoinedWire::read_from_prefix(&body[1..]) {
                    // Rooms without synced state send no snapshot.
                    self.finish_resync();
                    self.last_auth_error = None;
                    // Older servers do not say.
                    self.tick_rate = U16Wire::read_from_prefix(rest)
                        .ok()
                        .map(|(r, _)| r.val.get())
                        .filter(|&rate| rate > 0);
                    self.session.joined();
                    self.push_event(ClientEvent::Joined {
                        player_id: joined.player_id.get(),
                    });
                }
            }
            TAG_AUTH_ERROR => {
                if let Some((code, message)) = decode_auth_error(body) {
                    self.last_auth_error = Some((code, message.clone()));
                    self.push_event(ClientEvent::AuthError { code, message });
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
