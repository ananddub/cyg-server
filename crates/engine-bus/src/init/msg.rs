use oneshot::Sender;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use crate::init::frames::PeerId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RoomPhase {
    Created,
    #[default]
    Active,
    Hibernating,
    Closed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatchFinished {
    pub room: SmolStr,
    pub game_id: String,
    pub end_reason: String,
    pub start_at_unix: i64,
    pub ended_at_unix: i64,
    pub ticks: i64,
    pub peak_players: i64,
    pub snapshot_seq: i64,
    pub result: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoomSnapshot {
    pub room: SmolStr,
    pub backend: String,
    pub seq: i64,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct SnapshotFetch {
    pub room: SmolStr,
    pub reply: Sender<Option<RoomSnapshot>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoomOwnership {
    pub room: SmolStr,
    pub node: String,
    pub game: String,
    pub state: RoomPhase,
    pub peer: i64,
    pub tick: i64,
    pub snapshot_seq: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatWrite {
    pub room: SmolStr,
    pub write_id: String,
    pub tick: i64,
    pub seat: i64,
    pub stat: String,
    pub delta: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SeatUpdate {
    pub room: SmolStr,
    pub seat: i64,
    pub user_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReloadKind {
    Upload,
    Rollback,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WasmReload {
    pub game_id: String,
    pub game_key: String,
    pub version: i32,
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub kind: ReloadKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapReload {
    pub game_key: String,
    pub version: i32,
    pub format: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SettingsReload {
    pub tick_rate: u32,
}

/// How a peer is entitled to the seat it is binding to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SeatClaim {
    /// No matchmaking ticket: take any free seat.
    #[default]
    Open,
    /// A claimed seat ticket; its reservation is converted into the seat.
    Reserved(SmolStr),
    /// The seat token of a held (disconnected) player who is coming back.
    Resume(SmolStr),
}

impl SeatClaim {
    pub fn token(&self) -> Option<&SmolStr> {
        match self {
            Self::Open => None,
            Self::Reserved(token) | Self::Resume(token) => Some(token),
        }
    }
}

/// A room's request to the operator's backend.
#[derive(Debug, Clone)]
pub struct WebhookRequest {
    pub room: SmolStr,
    pub room_type: SmolStr,
    /// Distinguishes rooms that reuse an id, so replies reach only the asker.
    pub room_instance: u64,
    pub request_id: i32,
    pub event: SmolStr,
    pub data: String,
}

#[derive(Debug, Clone)]
pub struct WebhookReply {
    pub room: SmolStr,
    pub room_instance: u64,
    pub request_id: i32,
    /// HTTP status, or `0` if no response was received.
    pub status: u16,
    pub body: Vec<u8>,
}

/// Server -> backend event emitted by a room or by the host.
#[derive(Debug, Clone)]
pub struct BackendOut {
    pub room: SmolStr,
    pub room_type: SmolStr,
    pub room_instance: u64,
    pub event: SmolStr,
    pub data: Vec<u8>,
}

/// Backend -> server event; `room == None` is a broadcast (optionally filtered by `room_type`).
#[derive(Debug, Clone)]
pub struct BackendIn {
    pub seq: u64,
    pub room: Option<SmolStr>,
    pub room_type: Option<SmolStr>,
    pub event: SmolStr,
    pub data: Vec<u8>,
}

/// Connection state of the backend WebSocket link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BackendLink {
    Down = 0,
    Up = 1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRejection {
    pub code: i32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindResult {
    Bound(i64),
    Refused(Option<AuthRejection>),
}

#[derive(Debug)]
pub enum SimCommand {
    BindPeer {
        peer_id: PeerId,
        room: SmolStr,
        seat: SeatClaim,
        reply: Sender<BindResult>,
    },
    DropPeer {
        peer_id: PeerId,
    },
    /// The client left on purpose: no reconnection window.
    LeavePeer {
        peer_id: PeerId,
    },
    Event {
        room: SmolStr,
        target: Option<PeerId>,
        bytes: Vec<u8>,
    },
    PeerRtt {
        peer_id: PeerId,
        rtt_ms: f32,
        jitter_ms: f32,
    },
    /// How far behind the server a client says it draws other players.
    PeerViewDelay {
        peer_id: PeerId,
        delay_ms: u16,
    },
}

#[derive(Debug, Clone)]
pub enum VoiceCommand {
    JoinRoom {
        peer_id: PeerId,
        room: SmolStr,
    },
    LeaveRoom {
        peer_id: PeerId,
        room: SmolStr,
    },
    SetPosition {
        peer_id: PeerId,
        pos: [f32; 3],
    },
    SetGlobalMute {
        peer_id: PeerId,
        muted: bool,
    },
    SetDeafened {
        peer_id: PeerId,
        deafened: bool,
    },
    SetPeerMute {
        listener: PeerId,
        speaker: PeerId,
        muted: bool,
    },
    DropRoom {
        room: SmolStr,
    },
}
