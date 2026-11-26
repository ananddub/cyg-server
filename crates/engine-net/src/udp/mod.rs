//! UDP transport plane: shared `mio`/`quinn-udp` socket (`socket.rs`) + per-peer ARQ (`reliable.rs`).

pub mod socket;

pub use engine_webrtc_protocol::ReliableUdpState;
pub use socket::{MioPoller, MioUdpTransport, RecvMeta, UDP_TOKEN};
