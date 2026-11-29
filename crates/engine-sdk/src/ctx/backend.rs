//! Outbound backend WebSocket context (`RoomContext::backend()`).

use core::fmt;
use serde::Serialize;

use crate::backend::CygBackend;

/// Local/synchronous error returned when queueing an outbound backend event.
///
/// None of these variants mean "delivery failed"; once accepted (`Ok(())`),
/// the host handles acks, retries, and replay for the lifetime of the server process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitError {
    Disabled,
    QueueFull,
    TooLarge,
    BadEvent,
    Encode,
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("backend_ws is disabled"),
            Self::QueueFull => f.write_str("backend outbound queue is full"),
            Self::TooLarge => f.write_str("backend event name or payload exceeds limit"),
            Self::BadEvent => f.write_str("invalid or reserved backend event name"),
            Self::Encode => f.write_str("failed to serialize backend event payload"),
        }
    }
}

impl std::error::Error for EmitError {}

/// Handle for sending events to the operator's backend over the 2-way WebSocket.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackendCtx;

impl BackendCtx {
    /// Encode and queue a typed `#[derive(CygBackend)]` event.
    #[inline]
    pub fn send<T: CygBackend>(&self, ev: &T) -> Result<(), EmitError> {
        let (name, bytes) = ev.encode_backend().map_err(|_| EmitError::Encode)?;
        crate::abi::backend_emit_bytes(name, &bytes)
    }

    /// Serialize `data` as JSON and queue an ad-hoc event.
    #[inline]
    pub fn emit<D: Serialize + ?Sized>(&self, name: &str, data: &D) -> Result<(), EmitError> {
        let bytes = serde_json::to_vec(data).map_err(|_| EmitError::Encode)?;
        crate::abi::backend_emit_bytes(name, &bytes)
    }

    /// Queue a pre-encoded JSON string (or plain text, wrapped as a JSON string by the host).
    #[inline]
    pub fn emit_raw(&self, name: &str, json: &str) -> Result<(), EmitError> {
        crate::abi::backend_emit_bytes(name, json.as_bytes())
    }

    /// Informational only: true while the host reports the backend WebSocket as connected.
    #[inline]
    pub fn connected(&self) -> bool {
        crate::abi::backend_connected()
    }
}
