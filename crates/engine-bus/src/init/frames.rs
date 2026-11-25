use std::sync::Arc;
use bytes::Bytes;
use smol_str::SmolStr;

pub type PeerId = SmolStr;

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
    pub payload: [u8; 20],
    pub arrival_ns: u64,
    pub via: Via,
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
