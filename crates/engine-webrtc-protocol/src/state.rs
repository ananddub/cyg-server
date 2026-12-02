//! Codes of the server-to-client payload format, shared by the server, the guest
//! SDK and the client core so that they cannot drift apart.
//!
//! A payload is `[tag][body]`. The body of a [`tag::STATE`] payload is a stream of
//! operations, each `[op u8][node id i32 LE][operands]`, with values written as
//! `[kind u8][value]`.

use cyg_wire::bytes::BufMut;
use cyg_wire::{Reader, WriteExt};

/// First byte of a server payload.
pub mod tag {
    /// State operation stream.
    pub const STATE: u8 = 0x01;
    /// Named message: `[kind len u16][kind][payload]`.
    pub const MESSAGE: u8 = 0x02;
    /// `[server ms u32][input seq u32][payload]`.
    pub const STATE_TIMED: u8 = 0x03;
    /// Schema descriptor text.
    pub const SCHEMA: u8 = 0x04;
    /// Closes a join snapshot.
    pub const SYNC_END: u8 = 0x05;
    /// Reply to a ping: `[payload]`.
    pub const PONG: u8 = 0x06;
    /// Seat confirmed: `[player id i32]`.
    pub const JOINED: u8 = 0x07;
    /// Commands the room has processed: `[last number u32][server tick u32]`.
    /// Sent after the state of that tick.
    pub const COMMAND_ACK: u8 = 0x08;
    /// Join refused by the room: `[code i32 LE][reason len u16 LE][utf-8 reason]`.
    pub const AUTH_ERROR: u8 = 0x09;
    /// Client-to-server only: prefixes a typed input frame body (`[0x0A][input bytes]`) so an input
    /// whose own first byte equals [`MESSAGE`] is never read as a named message.
    pub const INPUT: u8 = 0x0A;
}

/// Encode a [`tag::AUTH_ERROR`] payload: `[tag::AUTH_ERROR][code i32 LE][len u16 LE][utf-8]`.
pub fn encode_auth_error(code: i32, message: &str) -> Vec<u8> {
    let max_bytes = 4096.min(u16::MAX as usize);
    let bytes = if message.len() <= max_bytes {
        message.as_bytes()
    } else {
        let mut end = max_bytes;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        &message.as_bytes()[..end]
    };
    let mut out = Vec::with_capacity(1 + 4 + 2 + bytes.len());
    out.put_u8(tag::AUTH_ERROR);
    out.put_i32_le(code);
    out.put_bytes_u16(bytes);
    out
}

/// Decode a [`tag::AUTH_ERROR`] payload (including its leading tag byte).
pub fn decode_auth_error(body: &[u8]) -> Option<(i32, String)> {
    let mut r = Reader::new(body);
    if r.u8()? != tag::AUTH_ERROR {
        return None;
    }
    let code = r.i32()?;
    Some((code, r.string_u16_lossy()?))
}

/// State operations and their operands (after the node id).
pub mod op {
    /// Set an entity field: `[field u8][value]`.
    pub const UPSERT: u8 = 1;
    /// Remove an entity or collection.
    pub const REMOVE: u8 = 2;
    /// `[key len u16][key][value]`.
    pub const MAP_SET: u8 = 3;
    /// `[key len u16][key]`.
    pub const MAP_DELETE: u8 = 4;
    /// `[index u32][value]`.
    pub const ARRAY_SET: u8 = 5;
    /// `[length u32]`.
    pub const ARRAY_LEN: u8 = 6;
    /// The node is the room's root state object.
    pub const ROOT: u8 = 7;
    /// Forget one entity field: `[field u8]`.
    pub const FIELD_CLEAR: u8 = 8;
    /// Forget a collection that left the client's view.
    pub const COLLECTION_DROP: u8 = 9;
    /// An (empty) map exists.
    pub const MAP_NEW: u8 = 10;
    /// When the changes of this payload were made: `[server ms u32]`, with the
    /// server tick in place of the node id. The last operation of a payload.
    pub const TIME: u8 = 11;
}

/// Value kinds.
pub mod kind {
    pub const I32: u8 = 1;
    pub const F32: u8 = 2;
    pub const BOOL: u8 = 3;
    /// `[len u16][utf-8]`.
    pub const STR: u8 = 4;
    /// Id of a nested entity or collection (`i32`).
    pub const REF: u8 = 5;
    pub const I64: u8 = 6;
    pub const U64: u8 = 7;
    pub const F64: u8 = 8;
    /// Two little-endian `f32`s (`x`, `y`).
    pub const VEC2: u8 = 9;
    /// Three little-endian `f32`s (`x`, `y`, `z`).
    pub const VEC3: u8 = 10;
}
