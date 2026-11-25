//! Pure Rust client protocol, schema descriptor, zero-alloc u8-keyed state cache, and timed-sync core.

use arrayvec::ArrayVec;
use bytemuck::{Pod, Zeroable, bytes_of};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::prediction::{InterpBuffer, PredictionState};

pub const OPCODE_INPUT: u8 = 1;
pub const OPCODE_DELTA: u8 = 3;
pub const OPCODE_VOICE: u8 = 5;

pub const TAG_STATE: u8 = 0x01;
pub const TAG_MESSAGE: u8 = 0x02;
pub const TAG_STATE_TIMED: u8 = 0x03;
pub const TAG_SCHEMA: u8 = 0x04;

pub const OP_UPSERT: u8 = 1;
pub const OP_REMOVE: u8 = 2;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct FrameHeader {
    pub opcode: u8,
    pub flags: u8,
    pub seq: u16,
    pub tick: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldMeta {
    pub kind: u8,
    pub name: SmolStr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EntityValue {
    I32(i32),
    F32(f32),
    Bool(bool),
    Str(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    SchemaReady,
    StateUpdated,
    EntityRemoved(i32),
    Message {
        kind: String,
        payload: Vec<u8>,
    },
    Timed {
        server_ms: u32,
        input_seq: u32,
        payload: Vec<u8>,
    },
    Voice {
        speaker: String,
        gain: f32,
        payload: Vec<u8>,
    },
}

pub struct ClientState {
    seq: u16,
    fields: FxHashMap<u8, FieldMeta>,
    fields_by_name: FxHashMap<SmolStr, u8>,
    entities: FxHashMap<i32, FxHashMap<u8, EntityValue>>,
    events: ArrayVec<ClientEvent, 64>,
    pub prediction: PredictionState,
    pub interp: InterpBuffer,
    #[cfg(not(target_arch = "wasm32"))]
    udp: Option<crate::net::UdpTransport>,
}

impl Default for ClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientState {
    pub fn new() -> Self {
        Self {
            seq: 1,
            fields: FxHashMap::default(),
            fields_by_name: FxHashMap::default(),
            entities: FxHashMap::default(),
            events: ArrayVec::new(),
            prediction: PredictionState::new(),
            interp: InterpBuffer::default(),
            #[cfg(not(target_arch = "wasm32"))]
            udp: None,
        }
    }

    fn push_event(&mut self, ev: ClientEvent) {
        if self.events.is_full() {
            self.events.remove(0);
        }
        self.events.push(ev);
    }

    fn next_seq(&mut self) -> u16 {
        let s = self.seq;
        self.seq = self.seq.wrapping_add(1).max(1);
        s
    }

    pub fn encode_frame(
        opcode: u8,
        flags: u8,
        seq: u16,
        tick: u32,
        payload: &[u8],
    ) -> SmallVec<[u8; 256]> {
        let hdr = FrameHeader {
            opcode,
            flags,
            seq: seq.to_le(),
            tick: tick.to_le(),
        };
        let mut out = SmallVec::with_capacity(8 + payload.len());
        out.extend_from_slice(bytes_of(&hdr));
        out.extend_from_slice(payload);
        out
    }

    pub fn encode_input(
        &mut self,
        reliable: bool,
        tick: u32,
        payload: &[u8],
    ) -> SmallVec<[u8; 256]> {
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_INPUT, u8::from(reliable), seq, tick, payload)
    }

    pub fn encode_voice(&mut self, opus_payload: &[u8]) -> SmallVec<[u8; 256]> {
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_VOICE, 0, seq, 0, opus_payload)
    }

    pub fn encode_message(&mut self, kind: &str, payload: &[u8]) -> SmallVec<[u8; 256]> {
        let k = kind.as_bytes();
        let k_len = k.len().min(u16::MAX as usize) as u16;
        let seq = self.next_seq();
        let hdr = FrameHeader {
            opcode: OPCODE_INPUT,
            flags: 1,
            seq: seq.to_le(),
            tick: 0,
        };
        let mut out = SmallVec::with_capacity(11 + k_len as usize + payload.len());
        out.extend_from_slice(bytes_of(&hdr));
        out.push(TAG_MESSAGE);
        out.extend_from_slice(&k_len.to_le_bytes());
        out.extend_from_slice(&k[..k_len as usize]);
        out.extend_from_slice(payload);
        out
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

        let body = if raw.len() >= 9 && raw[0] == OPCODE_DELTA && matches!(raw[8], 0x01..=0x04) {
            &raw[8..]
        } else {
            raw
        };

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
            _ => {}
        }
    }

    fn apply_schema_descriptor(&mut self, desc: &str) {
        self.fields.clear();
        self.fields_by_name.clear();
        for part in desc.split(',') {
            let mut it = part.split(':');
            let (Some(id_s), Some(kind_s), Some(name)) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            if let (Ok(id), Ok(kind)) = (id_s.parse::<u8>(), kind_s.parse::<u8>()) {
                let sname = SmolStr::new(name);
                self.fields_by_name.insert(sname.clone(), id);
                self.fields.insert(id, FieldMeta { kind, name: sname });
            }
        }
        self.push_event(ClientEvent::SchemaReady);
    }

    fn apply_state_delta(&mut self, buf: &[u8]) {
        let mut pos = 0usize;
        while pos < buf.len() {
            let op = buf[pos];
            pos += 1;
            if op == OP_REMOVE {
                if pos + 4 > buf.len() {
                    break;
                }
                let eid = i32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
                pos += 4;
                self.entities.remove(&eid);
                self.push_event(ClientEvent::EntityRemoved(eid));
            } else if op == OP_UPSERT {
                if pos + 6 > buf.len() {
                    break;
                }
                let eid = i32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
                pos += 4;
                let fid = buf[pos];
                let tag = buf[pos + 1];
                pos += 2;
                let val = match tag {
                    1 => {
                        let Some(slice) = buf.get(pos..pos + 4) else {
                            break;
                        };
                        pos += 4;
                        EntityValue::I32(i32::from_le_bytes([
                            slice[0], slice[1], slice[2], slice[3],
                        ]))
                    }
                    2 => {
                        let Some(slice) = buf.get(pos..pos + 4) else {
                            break;
                        };
                        pos += 4;
                        EntityValue::F32(f32::from_le_bytes([
                            slice[0], slice[1], slice[2], slice[3],
                        ]))
                    }
                    3 => {
                        if pos + 1 > buf.len() {
                            break;
                        }
                        let v = buf[pos] != 0;
                        pos += 1;
                        EntityValue::Bool(v)
                    }
                    4 => {
                        if pos + 2 > buf.len() {
                            break;
                        }
                        let s_len = u16::from_le_bytes([buf[pos], buf[pos + 1]]) as usize;
                        pos += 2;
                        if pos + s_len > buf.len() {
                            break;
                        }
                        let s = String::from_utf8_lossy(&buf[pos..pos + s_len]).into_owned();
                        pos += s_len;
                        EntityValue::Str(s)
                    }
                    _ => break,
                };
                self.entities.entry(eid).or_default().insert(fid, val);
            } else {
                break;
            }
        }
        self.push_event(ClientEvent::StateUpdated);
    }

    pub fn pop_event(&mut self) -> Option<ClientEvent> {
        if self.events.is_empty() {
            None
        } else {
            Some(self.events.remove(0))
        }
    }

    pub fn pending_events(&self) -> usize {
        self.events.len()
    }

    pub fn get_field(&self, entity_id: i32, name: &str) -> Option<&EntityValue> {
        let fid = self.fields_by_name.get(name)?;
        self.entities.get(&entity_id)?.get(fid)
    }

    pub fn get_f32(&self, entity_id: i32, name: &str) -> Option<f32> {
        match self.get_field(entity_id, name)? {
            EntityValue::F32(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_i32(&self, entity_id: i32, name: &str) -> Option<i32> {
        match self.get_field(entity_id, name)? {
            EntityValue::I32(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_bool(&self, entity_id: i32, name: &str) -> Option<bool> {
        match self.get_field(entity_id, name)? {
            EntityValue::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_str(&self, entity_id: i32, name: &str) -> Option<&str> {
        match self.get_field(entity_id, name)? {
            EntityValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn entity_ids(&self) -> SmallVec<[i32; 64]> {
        self.entities.keys().copied().collect()
    }

    pub fn schema_fields(&self) -> Vec<(u8, u8, &str)> {
        self.fields
            .iter()
            .map(|(&id, m)| (id, m.kind, m.name.as_str()))
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn connect_udp(&mut self, addr: &str) -> Result<(), std::io::Error> {
        self.udp = Some(crate::net::UdpTransport::connect(addr)?);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn disconnect(&mut self) {
        self.udp = None;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn send_input_net(&mut self, reliable: bool, tick: u32, payload: &[u8]) -> bool {
        let pkt = self.encode_input(reliable, tick, payload);
        if let Some(ref mut udp) = self.udp {
            udp.send_packet(&pkt).is_ok()
        } else {
            false
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn send_msg_net(&mut self, kind: &str, payload: &[u8]) -> bool {
        let pkt = self.encode_message(kind, payload);
        if let Some(ref mut udp) = self.udp {
            udp.send_packet(&pkt).is_ok()
        } else {
            false
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn poll_net(&mut self) -> usize {
        let Some(mut udp) = self.udp.take() else {
            return 0;
        };
        let n = udp.poll(self);
        self.udp = Some(udp);
        n
    }
}
