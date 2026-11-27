use std::sync::Arc;
use bytes::Bytes;
use smol_str::SmolStr;

pub type PeerId = SmolStr;

/// Largest client input accepted into the simulation.
pub use engine_constants::bus::MAX_INPUT_BYTES;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Via {
    NativeUdp,
    Browser,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum FrameKind {
    Unreliable,
    Reliable,
}

#[derive(Clone, Debug)]
pub struct InputMsg {
    pub player_id: i64,
    pub seq: u16,
    pub payload: Bytes,
    pub arrival_ns: u64,
    pub via: Via,
    /// `payload` is the body of a command frame, not a plain input.
    pub command: bool,
}

#[derive(Debug, Clone)]
pub struct OutFrame {
    pub peer_id: PeerId,
    pub kind: FrameKind,
    pub bytes: Bytes,
}

#[derive(Debug, Clone)]
pub struct SimEvent {
    pub room: SmolStr,
    pub tick: i64,
    pub seq: u64,
    pub target: i64,
    pub event: Arc<str>,
    pub payload: Bytes,
}
