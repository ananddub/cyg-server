//! Typed backend event codec (`#[derive(CygBackend)]`).

use core::fmt;

/// Error returned when encoding a [`CygBackend`] event fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCodecError;

impl fmt::Display for BackendCodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failed to encode backend event payload")
    }
}

impl std::error::Error for BackendCodecError {}

/// Typed two-way backend event enum derived by `#[derive(CygBackend)]`.
pub trait CygBackend: Sized {
    /// Encode as `(event_name, json_payload_bytes)`. Never panics.
    fn encode_backend(&self) -> Result<(&'static str, Vec<u8>), BackendCodecError>;
    /// Decode an `(event, data)` pair. Returns `None` on unknown event or payload decode failure.
    fn decode_backend(event: &str, data: &[u8]) -> Option<Self>;
    /// All event names declared on this enum.
    const EVENTS: &'static [&'static str];
}
