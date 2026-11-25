//! Protocol framing and fragmentation error types.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("truncated wire frame: expected at least {expected} bytes, got {actual}")]
    TruncatedFrame { expected: usize, actual: usize },

    #[error("unknown wire opcode: {0}")]
    InvalidOpcode(u8),

    #[error("payload requires {count} fragments, exceeding max {max}")]
    TooManyFragments { count: usize, max: u16 },

    #[error("invalid fragment index {idx} for count {count}")]
    InvalidFragment { idx: u16, count: u16 },

    #[error("reassembled payload length mismatch")]
    LengthMismatch,
}
