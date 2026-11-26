//! Signaling message schemas and error types.

use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use thiserror::Error;

pub type PeerId = SmolStr;
pub type RoomId = SmolStr;

/// Longest peer or room identifier accepted from a client.
pub const MAX_ID_LEN: usize = 64;
/// Largest signaling message (SDP offers are a few KiB).
pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;
/// Signaling connections held at once.
pub const MAX_SIGNAL_PEERS: usize = 10_000;
/// Messages queued for the game server before senders are refused.
pub const SERVER_SINK_CAPACITY: usize = 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SignalError {
    #[error("target peer not found: {0}")]
    PeerNotFound(PeerId),

    #[error("peer already registered: {0}")]
    PeerAlreadyExists(PeerId),

    #[error("peer outbound channel full: {0}")]
    ChannelFull(PeerId),

    #[error("peer outbound channel closed: {0}")]
    ChannelClosed(PeerId),

    #[error("invalid or reserved identifier")]
    InvalidId,

    #[error("too many signaling peers")]
    TooManyPeers,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignalMsg {
    Join {
        room: RoomId,
        peer_id: PeerId,
    },
    Offer {
        from: PeerId,
        to: PeerId,
        sdp: String,
    },
    Answer {
        from: PeerId,
        to: PeerId,
        sdp: String,
    },
    Ice {
        from: PeerId,
        to: PeerId,
        candidate: String,
        #[serde(default)]
        sdp_mid: Option<String>,
        #[serde(default)]
        sdp_mline_index: Option<u16>,
    },
    PeerJoined {
        peer_id: PeerId,
    },
    PeerLeft {
        peer_id: PeerId,
    },
    Error {
        message: String,
    },
}
