//! Error types for dynamic schema encoding, decoding, compression, and validation.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum SchemaError {
    #[error("binary packet decode failed: {0}")]
    Bitcode(#[from] bitcode::Error),

    #[error("lz4 snapshot decompression failed: {0}")]
    Decompress(#[from] lz4_flex::block::DecompressError),

    #[error("snapshot declares {declared} bytes, exceeding the {max} byte limit")]
    SnapshotTooLarge { declared: usize, max: usize },

    #[error("invalid schema descriptor: {0}")]
    InvalidDescriptor(&'static str),

    #[error("field index {field_idx} out of bounds or type mismatch")]
    FieldMismatch { field_idx: u8 },
}
