//! Signaling message schemas and error types.

use std::net::SocketAddr;

use axum::extract::connect_info::Connected;
use axum::serve::IncomingStream;
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use thiserror::Error;
use tokio::net::TcpListener;

/// Where a request came from, for servers that pass it to the router (axum's
/// `into_make_service_with_connect_info`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientAddr(pub SocketAddr);

impl Connected<IncomingStream<'_, TcpListener>> for ClientAddr {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

pub type PeerId = SmolStr;
pub type RoomId = SmolStr;

pub use engine_constants::signaling::{
    MAX_ID_LEN, MAX_SIGNAL_BYTES, MAX_SIGNAL_PEERS, SERVER_SINK_CAPACITY,
};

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

    #[error("too many signaling connections from this address")]
    TooManyFromAddress,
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

impl SignalMsg {
    /// `(from, to)` for peer-to-peer signals (offer, answer, ICE); `None` otherwise.
    pub fn route(&self) -> Option<(&PeerId, &PeerId)> {
        match self {
            Self::Offer { from, to, .. }
            | Self::Answer { from, to, .. }
            | Self::Ice { from, to, .. } => Some((from, to)),
            _ => None,
        }
    }
}
