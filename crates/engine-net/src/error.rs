//! Network transport error types.

use engine_webrtc_protocol::ProtocolError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("wire protocol error: {0}")]
    Protocol(#[from] ProtocolError),

    #[error("webrtc error: {0}")]
    WebRtc(String),

    #[error("websocket error: {0}")]
    WebSocket(#[from] tungstenite::Error),

    #[error("quic error: {0}")]
    Quic(String),

    #[error("TLS error: {0}")]
    Tls(String),

    #[error("peer not found: {0}")]
    PeerNotFound(String),
}
