//! WebRTC DataChannel zero-copy framing, MTU fragmentation, and quantization.

pub mod bitstream;
pub mod command;
pub mod congestion;
pub mod error;
pub mod fragment;
pub mod frames;
pub mod quantize;
pub mod reliable;
#[cfg(feature = "secure")]
pub mod secure;
pub mod state;

#[cfg(feature = "schema")]
pub use engine_schema::{WireMessage, decode_wire, encode_wire};
pub use bitstream::{BitReader, BitWriter};
pub use command::{
    MAX_COMMAND_BYTES, MAX_COMMANDS_PER_FRAME, decode_commands, encode_commands,
};
pub use congestion::{AimdConfig, AimdController, CongestionReason, CongestionState};
pub use error::ProtocolError;
pub use fragment::{
    DeltaFragHeader, FRAGMENT_TTL_MS, FragmentAssembler, MAX_FRAG_BODY, MAX_FRAGMENTS,
    MAX_MESSAGE, MAX_PENDING_MESSAGES, fragment_frames, fragment_payload,
};
pub use frames::{
    AckFrame, ChecksumFrame, FrameFlags, FrameHeader, MAX_FRAME, Opcode, decode_frame,
    encode_frame, is_newer_seq,
};
pub use reliable::{
    CLOCK_NONCE, DEFAULT_MAX_RETRIES, HEARTBEAT_NONCE, ReliableUdpState, ReorderBuffer,
    SEND_WINDOW, decode_ack, decode_close, encode_ack, encode_close, is_clock_nonce,
};
pub use quantize::{
    ANGLE_SCALE, LEN_SCALE, dequantize_angle, dequantize_len, quantize_angle, quantize_len,
};

#[cfg(all(test, feature = "secure"))]
mod secure_tests;
#[cfg(test)]
mod tests;
