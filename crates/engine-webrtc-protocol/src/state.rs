//! Codes of the server-to-client payload format, shared by the server, the guest
//! SDK and the client core so that they cannot drift apart.
//!
//! A payload is `[tag][body]`. The body of a [`tag::STATE`] payload is a stream of
//! operations, each `[op u8][node id i32 LE][operands]`, with values written as
//! `[kind u8][value]`.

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
    out.push(tag::AUTH_ERROR);
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// Decode a [`tag::AUTH_ERROR`] payload (including its leading tag byte).
pub fn decode_auth_error(body: &[u8]) -> Option<(i32, String)> {
    if body.first().copied() != Some(tag::AUTH_ERROR) || body.len() < 7 {
        return None;
    }
    let code = i32::from_le_bytes(body[1..5].try_into().ok()?);
    let len = u16::from_le_bytes(body[5..7].try_into().ok()?) as usize;
    let msg_bytes = body.get(7..7 + len)?;
    Some((code, String::from_utf8_lossy(msg_bytes).into_owned()))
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
