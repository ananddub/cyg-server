//! Centralized tuning constants, physical bounds, protocol limits, and default configurations.
//!
//! Provides a single source of truth across all engine crates with zero runtime overhead
//! and zero external dependencies. Each crate's constants are cleanly namespaced under its
//! respective domain module.

pub mod bus;
pub mod config;
pub mod core;
pub mod manager;
pub mod net;
pub mod physics;
pub mod schema;
pub mod sdk;
pub mod server;
pub mod signaling;
pub mod wasm;
pub mod webrtc;

// Common re-exports for convenience
pub use bus::*;
pub use config::*;
pub use core::*;
pub use manager::*;
pub use net::*;
pub use physics::*;
pub use schema::*;
pub use sdk::*;
pub use server::*;
pub use signaling::*;
pub use wasm::*;
pub use webrtc::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_sanity_check() {
        assert!(DEFAULT_MAX_PACKET_BYTES >= 576); // Safe internet MTU min
        assert!(INITIAL_CWND_PACKETS >= MIN_CWND_PACKETS);
        assert!(MAX_CWND_PACKETS >= INITIAL_CWND_PACKETS);
        assert!(HEADSHOT_DAMAGE_MULTIPLIER > CHEST_DAMAGE_MULTIPLIER);
        assert!(CHEST_DAMAGE_MULTIPLIER > LIMB_DAMAGE_MULTIPLIER);
        assert!(OWNER_ENTITY_PRIORITY > INTERACTING_ENTITY_PRIORITY);
        assert!(INTERACTING_ENTITY_PRIORITY > IDLE_ENTITY_PRIORITY);
        assert!(bus::DELTA_HARD_LIMIT > bus::DELTA_SOFT_LIMIT);
        assert!(server::DEFAULT_SEAT_TTL_MS > 0);
        assert!(wasm::MAX_OUTBOUND_BYTES > 0);
        assert!(webrtc::MAX_FRAGMENTS > 0);
    }
}
