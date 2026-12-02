//! Compact zero-dependency binary envelope for typed `onMessage` and state sync payloads.

use cyg_wire::{Reader, WriteExt as _};
use engine_webrtc_protocol::state::tag;

pub const TAG_STATE: u8 = tag::STATE;
pub const TAG_MESSAGE: u8 = tag::MESSAGE;
pub const TAG_STATE_TIMED: u8 = tag::STATE_TIMED;
/// Client-to-server input prefix: `[0x0A][input bytes]`.
pub const TAG_INPUT: u8 = tag::INPUT;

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
    out.put_num(s_now_ms);
    out.put_num(input_seq);
    out.extend_from_slice(state_bytes);
    out
}

/// Encode a named message frame: `[0x02][type_len: u16 LE][msg_type UTF-8][payload...]`.
pub fn encode_message(msg_type: &str, payload: &[u8]) -> Vec<u8> {
    let type_bytes = msg_type.as_bytes();
    let type_len = type_bytes.len().min(u16::MAX as usize) as u16;
    let mut out = Vec::with_capacity(3 + type_len as usize + payload.len());
    out.push(TAG_MESSAGE);
    out.put_num(type_len);
    out.extend_from_slice(&type_bytes[..type_len as usize]);
    out.extend_from_slice(payload);
    out
}

/// Decode a binary envelope frame into `State` or `Message`.
pub fn decode_envelope(raw: &[u8]) -> Option<Envelope<'_>> {
    let (&tag, body) = raw.split_first()?;
    let mut r = Reader::new(body);
    match tag {
        TAG_STATE => Some(Envelope::State(body)),
        TAG_STATE_TIMED => {
            let s_now_ms = r.u32()?;
            let input_seq = r.u32()?;
            Some(Envelope::StateTimed {
                s_now_ms,
                input_seq,
                payload: r.rest(),
            })
        }
        TAG_MESSAGE => {
            let msg_type = r.str_u16()?;
            Some(Envelope::Message {
                msg_type,
                payload: r.rest(),
            })
        }
        _ => None,
    }
}
