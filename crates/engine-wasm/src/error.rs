//! Error types for WASM module compilation, host calls, traps, and snapshots.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum WasmError {
    #[error("wasmtime error: {0}")]
    Wasmtime(#[from] wasmtime::Error),

    #[error("missing required guest export: {0}")]
    MissingExport(&'static str),

    #[error("guest memory access out of bounds")]
    MemoryOutOfBounds,

    #[error("snapshot decompression failed: {0}")]
    Decompress(#[from] lz4_flex::block::DecompressError),
}
