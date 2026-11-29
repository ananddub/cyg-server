//! Shared wire codecs (`[u16 opcode_le][payload]`, `postcard`, `serde_json`, `bytemuck`)
//! compatible with `engine-sdk`'s `CygInput` / `CygMessage` frames.

use serde::{Serialize, de::DeserializeOwned};

/// Encode a tagged binary command (`[u16 opcode_le][payload]`), matching `CygInput` framing.
#[must_use]
pub fn encode_tagged_command(opcode: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + payload.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Decode a tagged binary command (`[u16 opcode_le][payload]`).
#[must_use]
pub fn decode_tagged_command(bytes: &[u8]) -> Option<(u16, &[u8])> {
    let header: [u8; 2] = bytes.get(..2)?.try_into().ok()?;
    Some((u16::from_le_bytes(header), &bytes[2..]))
}

/// Serialize a shared struct/enum to compact `postcard` bytes.
pub fn to_postcard<T: Serialize>(value: &T) -> Result<Vec<u8>, postcard::Error> {
    postcard::to_allocvec(value)
}

/// Deserialize a shared struct/enum from `postcard` bytes.
pub fn from_postcard<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, postcard::Error> {
    postcard::from_bytes(bytes)
}

/// Serialize a shared message/event to JSON bytes.
pub fn to_json_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(value)
}

/// Deserialize a shared message/event from JSON bytes.
pub fn from_json_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice(bytes)
}
