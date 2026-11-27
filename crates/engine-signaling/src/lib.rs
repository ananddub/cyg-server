//! WebRTC signaling hub (`scc::HashMap`) and Axum WebSocket router.

pub mod hub;
pub mod router;
pub mod tls;
pub mod types;

pub use hub::{Authorizer, SignalHub};
pub use router::signaling_router;
pub use tls::TlsListener;
pub use types::{ClientAddr, PeerId, RoomId, SignalError, SignalMsg};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
