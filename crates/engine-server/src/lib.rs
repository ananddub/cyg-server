//! Authoritative game host, pinned simulation loop, pinned `mio` UDP pump, and watchdog.

pub mod error;
pub mod host;
pub mod matchmake;
pub mod net;
pub mod rooms;
pub mod sim;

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
mod review_tests;
#[cfg(test)]
mod tests;
