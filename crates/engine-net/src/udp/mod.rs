//! UDP transport plane: shared `mio`/`quinn-udp` socket (`socket.rs`) + per-peer ARQ (`reliable.rs`).

pub mod reliable;
pub mod socket;

pub use reliable::ReliableUdpState;
pub use socket::{MioPoller, MioUdpTransport, RecvMeta, UDP_TOKEN};
