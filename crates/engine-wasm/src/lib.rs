//! Wasmtime sandbox runtime, pooling allocator, epoch watchdog, and LZ4 memory snapshots.

pub mod error;
pub mod room;
pub mod runtime;
pub mod state;
pub mod wit_host;

pub use error::WasmError;
pub use room::WasmRoom;
pub use runtime::WasmRuntime;
pub use state::{HostState, OutboundDelta};

#[cfg(test)]
mod tests;
