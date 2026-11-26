//! WebRTC DataChannel zero-copy framing, MTU fragmentation, and quantization.

pub mod error;
pub mod fragment;
pub mod frames;
pub mod quantize;
pub mod reliable;

#[cfg(feature = "schema")]
pub use engine_schema::{WireMessage, decode_wire, encode_wire};
pub use error::ProtocolError;
pub use fragment::{
    DeltaFragHeader, FRAGMENT_TTL_MS, FragmentAssembler, MAX_FRAG_BODY, MAX_FRAGMENTS,
    MAX_MESSAGE, MAX_PENDING_MESSAGES, fragment_frames, fragment_payload,
};
pub use frames::{
    AckFrame, ChecksumFrame, FrameFlags, FrameHeader, MAX_FRAME, Opcode, decode_frame,
    encode_frame, is_newer_seq,
};
pub use reliable::{DEFAULT_MAX_RETRIES, ReliableUdpState, SEND_WINDOW, decode_ack, encode_ack};
pub use quantize::{
    ANGLE_SCALE, LEN_SCALE, dequantize_angle, dequantize_len, quantize_angle, quantize_len,
};

#[cfg(test)]
mod tests;
