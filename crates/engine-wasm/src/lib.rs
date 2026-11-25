//! Wasmtime sandbox runtime, pooling allocator, epoch watchdog, and LZ4 memory snapshots.

pub mod error;
pub mod host_api;
pub mod room;
pub mod runtime;

pub use error::WasmError;
pub use host_api::HostState;
pub use room::WasmRoom;
pub use runtime::WasmRuntime;

#[cfg(test)]
mod tests;
