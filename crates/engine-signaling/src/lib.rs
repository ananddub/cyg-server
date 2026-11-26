//! WebRTC signaling hub (`scc::HashMap`) and Axum WebSocket router.

pub mod hub;
pub mod router;
pub mod types;

pub use hub::SignalHub;
pub use router::signaling_router;
pub use types::{PeerId, RoomId, SignalError, SignalMsg};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
