//! Authoritative game host, simulation loop, live UDP netcode pump, and watchdog.

pub mod error;
pub mod host;
pub mod net_pump;
pub mod sim;

pub use error::ServerError;
pub use host::GameHost;
pub use net_pump::run_udp_pump;

#[cfg(test)]
mod tests;
