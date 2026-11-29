//! Authoritative game host, pinned simulation loop, pinned `mio` UDP pump, and watchdog.

pub mod auth;
pub mod backend_ws;
#[cfg(test)]
mod command_tests;
mod commands;
pub mod error;
pub mod host;
pub mod matchmake;
pub mod net;
pub mod rooms;
pub mod sim;
pub mod webhook;

pub use error::ServerError;
pub use host::GameHost;

#[cfg(feature = "tracy")]
pub fn tracy_layer<S>() -> tracing_tracy::TracyLayer<tracing_tracy::DefaultConfig>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    tracing_tracy::TracyLayer::default()
}
pub use net::{PacketKind, classify_packet, run_mio_udp_pump};

#[cfg(test)]
mod backend_ws_tests;
#[cfg(test)]
mod feature_tests;
#[cfg(test)]
mod flows_transport_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod rtt_tests;
#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod udp_session_tests;
#[cfg(test)]
mod ws_session_tests;
