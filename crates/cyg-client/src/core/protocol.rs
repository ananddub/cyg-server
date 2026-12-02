//! Wire constants and the frame header.

use engine_webrtc_protocol::state::{op, tag};
pub use engine_webrtc_protocol::{FrameHeader, Opcode};
use zerocopy::{FromBytes, Immutable, KnownLayout, Unaligned, little_endian::{F32, I32, U16, U32}};

pub const OPCODE_INPUT: u8 = Opcode::Input as u8;
pub const OPCODE_DELTA: u8 = Opcode::Delta as u8;
pub const OPCODE_VOICE: u8 = Opcode::Voice as u8;
pub const OPCODE_JOIN: u8 = Opcode::Join as u8;
pub const OPCODE_LEAVE: u8 = Opcode::Leave as u8;
pub const OPCODE_PING: u8 = Opcode::Ping as u8;
pub const OPCODE_COMMAND: u8 = Opcode::Command as u8;

pub const TAG_STATE: u8 = tag::STATE;
pub const TAG_MESSAGE: u8 = tag::MESSAGE;
pub const TAG_INPUT: u8 = tag::INPUT;
pub const TAG_STATE_TIMED: u8 = tag::STATE_TIMED;
pub const TAG_SCHEMA: u8 = tag::SCHEMA;
/// Closes a join snapshot.
pub const TAG_SYNC_END: u8 = tag::SYNC_END;
pub const TAG_PONG: u8 = tag::PONG;
/// Seat confirmed: carries this client's player id.
pub const TAG_JOINED: u8 = tag::JOINED;
/// The server processed commands up to a number.
pub const TAG_COMMAND_ACK: u8 = tag::COMMAND_ACK;
/// Join refused by the room: carries `code` and `message`.
pub const TAG_AUTH_ERROR: u8 = tag::AUTH_ERROR;

pub const OP_UPSERT: u8 = op::UPSERT;
pub const OP_REMOVE: u8 = op::REMOVE;
pub const OP_MAP_SET: u8 = op::MAP_SET;
pub const OP_MAP_DELETE: u8 = op::MAP_DELETE;
pub const OP_ARRAY_SET: u8 = op::ARRAY_SET;
pub const OP_ARRAY_LEN: u8 = op::ARRAY_LEN;
pub const OP_ROOT: u8 = op::ROOT;
pub const OP_FIELD_CLEAR: u8 = op::FIELD_CLEAR;
pub const OP_COLLECTION_DROP: u8 = op::COLLECTION_DROP;
pub const OP_MAP_NEW: u8 = op::MAP_NEW;
pub const OP_TIME: u8 = op::TIME;

#[repr(C)]
#[derive(FromBytes, Immutable, KnownLayout, Unaligned)]
pub(super) struct CommandAckWire {
    pub number: U32,
    pub tick: U32,
}

#[repr(C)]
#[derive(FromBytes, Immutable, KnownLayout, Unaligned)]
pub(super) struct TimedHeaderWire {
    pub server_ms: U32,
    pub input_seq: U32,
}

#[repr(C)]
#[derive(FromBytes, Immutable, KnownLayout, Unaligned)]
pub(super) struct Vec3Wire {
    pub x: F32,
    pub y: F32,
    pub z: F32,
}

#[repr(C)]
#[derive(FromBytes, Immutable, KnownLayout, Unaligned)]
pub(super) struct JoinedWire {
    pub player_id: I32,
}

#[repr(C)]
#[derive(FromBytes, Immutable, KnownLayout, Unaligned)]
pub(super) struct U16Wire {
    pub val: U16,
}
