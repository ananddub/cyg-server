//! Wasmtime Core WASM sandbox runtime, pooling allocator, epoch watchdog, and host bridges.

pub mod error;
pub mod host;
pub mod room;
pub mod runtime;
pub mod state;

pub use error::WasmError;
pub use room::WasmRoom;
pub use runtime::WasmRuntime;
pub use state::{HostState, OutboundDelta};
pub type WasmPreInstance = wasmtime::InstancePre<HostState>;

#[cfg(test)]
mod tests;
