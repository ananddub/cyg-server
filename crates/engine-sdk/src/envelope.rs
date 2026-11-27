//! Compact zero-dependency binary envelope for typed `onMessage` and state sync payloads.

use engine_webrtc_protocol::state::tag;

pub const TAG_STATE: u8 = tag::STATE;
pub const TAG_MESSAGE: u8 = tag::MESSAGE;
pub const TAG_STATE_TIMED: u8 = tag::STATE_TIMED;

#[derive(Debug, PartialEq, Eq)]
pub enum Envelope<'a> {
    State(&'a [u8]),
    StateTimed {
        s_now_ms: u32,
        input_seq: u32,
        payload: &'a [u8],
    },
    Message {
        msg_type: &'a str,
        payload: &'a [u8],
    },
}

/// Encode a state snapshot/delta frame: `[0x01][state_bytes...]`.
pub fn encode_state(state_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + state_bytes.len());
    out.push(TAG_STATE);
    out.extend_from_slice(state_bytes);
    out
}

/// Encode a TIMED state frame: `[0x03][s_now_ms: u32 LE][input_seq: u32 LE][state_bytes...]`.
pub fn encode_state_timed(s_now_ms: u32, input_seq: u32, state_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + state_bytes.len());
    out.push(TAG_STATE_TIMED);
    out.extend_from_slice(&s_now_ms.to_le_bytes());
    out.extend_from_slice(&input_seq.to_le_bytes());
    out.extend_from_slice(state_bytes);
    out
}

/// Encode a named message frame: `[0x02][type_len: u16 LE][msg_type UTF-8][payload...]`.
pub fn encode_message(msg_type: &str, payload: &[u8]) -> Vec<u8> {
    let type_bytes = msg_type.as_bytes();
    let type_len = type_bytes.len().min(u16::MAX as usize) as u16;
    let mut out = Vec::with_capacity(3 + type_len as usize + payload.len());
    out.push(TAG_MESSAGE);
    out.extend_from_slice(&type_len.to_le_bytes());
    out.extend_from_slice(&type_bytes[..type_len as usize]);
    out.extend_from_slice(payload);
    out
}

/// Decode a binary envelope frame into `State` or `Message`.
pub fn decode_envelope(raw: &[u8]) -> Option<Envelope<'_>> {
    let &tag = raw.first()?;
    match tag {
        TAG_STATE => Some(Envelope::State(&raw[1..])),
        TAG_STATE_TIMED => {
            if raw.len() < 9 {
                return None;
            }
            let s_now_ms = u32::from_le_bytes([raw[1], raw[2], raw[3], raw[4]]);
            let input_seq = u32::from_le_bytes([raw[5], raw[6], raw[7], raw[8]]);
            Some(Envelope::StateTimed {
                s_now_ms,
                input_seq,
                payload: &raw[9..],
            })
        }
        TAG_MESSAGE => {
            if raw.len() < 3 {
                return None;
            }
            let type_len = u16::from_le_bytes([raw[1], raw[2]]) as usize;
            let body_start = 3 + type_len;
            if raw.len() < body_start {
                return None;
            }
            let msg_type = std::str::from_utf8(&raw[3..body_start]).ok()?;
            Some(Envelope::Message {
                msg_type,
                payload: &raw[body_start..],
            })
        }
        _ => None,
    }
}
