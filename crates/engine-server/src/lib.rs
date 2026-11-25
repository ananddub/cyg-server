//! Authoritative game host, pinned simulation loop, pinned `mio` UDP pump, and watchdog.

pub mod error;
pub mod host;
pub mod matchmake;
pub mod net;
pub mod rooms;
pub mod sim;

pub use error::ServerError;
pub use host::GameHost;
pub use net::{PacketKind, classify_packet, run_mio_udp_pump};

#[cfg(test)]
mod tests;
