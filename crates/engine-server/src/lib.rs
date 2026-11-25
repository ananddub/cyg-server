//! Authoritative game host, pinned simulation loop, pinned `mio` UDP pump, and watchdog.

pub mod error;
pub mod host;
pub mod net_pump;
pub mod sim;

pub use error::ServerError;
pub use host::GameHost;
pub use net_pump::{PacketKind, classify_packet, run_mio_udp_pump};

#[cfg(test)]
mod tests;
