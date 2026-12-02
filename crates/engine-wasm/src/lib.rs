//! Wasmtime Core WASM sandbox runtime, pooling allocator, epoch watchdog, and host bridges.

pub mod error;
pub mod host;
pub mod room;
pub mod runtime;
pub mod state;
pub mod sync;

pub use error::WasmError;
pub use room::{AuthRefusal, WasmRoom};
pub use runtime::WasmRuntime;
pub use engine_webrtc_protocol::state::tag::SYNC_END as TAG_SYNC_END;
pub use sync::{EntityVal, MAX_ENTITY_FIELDS, SyncState};
pub use state::{
    ListingRequest,  MAX_GUEST_READ, MAX_OUTBOUND_BYTES, MAX_OUTBOUND_MESSAGES,
};
pub use state::{HostState, OutboundDelta};
pub type WasmPreInstance = wasmtime::InstancePre<HostState>;

#[cfg(test)]
mod abi_fuzz_tests;
#[cfg(test)]
mod input_variant_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;
