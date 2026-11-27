//! Wire constants and the frame header.

use bytemuck::{Pod, Zeroable};
use engine_webrtc_protocol::state::{op, tag};

pub const OPCODE_INPUT: u8 = 1;
pub const OPCODE_DELTA: u8 = 3;
pub const OPCODE_VOICE: u8 = 5;
pub const OPCODE_JOIN: u8 = 8;
pub const OPCODE_LEAVE: u8 = 9;
pub const OPCODE_PING: u8 = 10;
pub const OPCODE_COMMAND: u8 = 11;

pub const TAG_STATE: u8 = tag::STATE;
pub const TAG_MESSAGE: u8 = tag::MESSAGE;
pub const TAG_STATE_TIMED: u8 = tag::STATE_TIMED;
pub const TAG_SCHEMA: u8 = tag::SCHEMA;
/// Closes a join snapshot.
pub const TAG_SYNC_END: u8 = tag::SYNC_END;
pub const TAG_PONG: u8 = tag::PONG;
/// Seat confirmed: carries this client's player id.
pub const TAG_JOINED: u8 = tag::JOINED;
/// The server processed commands up to a number.
pub const TAG_COMMAND_ACK: u8 = tag::COMMAND_ACK;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
pub struct FrameHeader {
    pub opcode: u8,
    pub flags: u8,
    pub seq: u16,
    pub tick: u32,
}
