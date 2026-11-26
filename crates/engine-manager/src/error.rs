//! Room lifecycle and supervisor error types.

use smol_str::SmolStr;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManagerError {
    #[error("maximum concurrent rooms reached ({0})")]
    MaxRoomsReached(u32),

    #[error("room already exists: {0}")]
    RoomAlreadyExists(SmolStr),

    #[error("room not found: {0}")]
    RoomNotFound(SmolStr),

    #[error("room is full: {0}")]
    RoomFull(SmolStr),

    #[error("invalid or expired seat token")]
    InvalidSeatToken,

    #[error("secure random source unavailable")]
    EntropyUnavailable,
}
