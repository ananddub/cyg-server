//! Pure sync/sans-I/O multi-transport network plane: Pinned `mio` UDP (`SO_REUSEPORT`) & WebSocket (`tungstenite`), Reliable UDP ARQ, WebRTC (`str0m`), and QUIC (`quinn-proto`).

pub mod error;
pub mod quic;
pub mod udp;
pub mod webrtc;
pub mod ws_mio;

pub use error::NetError;
pub use quic::{QuicEngine, QuicEvent, generate_self_signed_server_config};
pub use udp::{MioPoller, MioUdpTransport, RecvMeta, ReliableUdpState, UDP_TOKEN};
pub use webrtc::WebRtcPeer;
pub use ws_mio::{MioWsConn, MioWsListener, WS_LISTENER_TOKEN, WS_PEER_TOKEN_BASE};

#[cfg(test)]
mod tests;
