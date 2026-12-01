//! Pure sync/sans-I/O multi-transport network plane: Pinned `mio` UDP (`SO_REUSEPORT`) & WebSocket (`tungstenite`), Reliable UDP ARQ, WebRTC (`str0m`), and QUIC (`quinn-proto`).

pub mod error;
pub mod quic;
pub mod tls;
pub mod udp;
pub mod webrtc;
pub mod ws_mio;

pub use error::NetError;
pub use quic::{
    QUIC_MAX_STREAM_MESSAGE, QuicEngine, QuicEvent, generate_self_signed_server_config,
};
pub use tls::{ServerStream, load_tls};
pub use udp::{MioPoller, MioUdpTransport, RecvMeta, ReliableUdpState, UDP_TOKEN};
pub use webrtc::{WebRtcPeer, announced_candidates, candidate_addr};
pub use ws_mio::{
    MioWsConn, MioWsListener, WS_LISTENER_TOKEN, WS_MAX_MESSAGE_BYTES, WS_MAX_WRITE_BUFFER_BYTES,
    WS_PEER_TOKEN_BASE,
};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod edge_tests;
