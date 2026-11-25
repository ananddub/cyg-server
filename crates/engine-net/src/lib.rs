//! Multi-transport network plane: Pinned `mio` UDP (`SO_REUSEPORT`), Reliable UDP ARQ, WebRTC (`str0m`), WebSocket (`tokio-tungstenite`), QUIC (`quinn-proto`), and `PeerRegistry`.

pub mod error;
pub mod quic;
pub mod transport;
pub mod udp;
pub mod webrtc;
pub mod ws;

pub use error::NetError;
pub use quic::{QuicEngine, QuicEvent, generate_self_signed_server_config};
pub use transport::{PeerRegistry, PeerSession};
pub use udp::{MioPoller, MioUdpTransport, RecvMeta, ReliableUdpState, UDP_TOKEN};
pub use webrtc::WebRtcPeer;
pub use ws::WsPeer;

#[cfg(test)]
mod tests;
