//! Engine SDK wire tags, operation codes, and FFI constants.

/// Maximum number of blast/ray hit results returned across FFI ABI boundary.
pub const MAX_BLAST_HITS: usize = 128;

// ─── State Operation Codes ───────────────────────────────────────────────────

pub const OP_UPSERT: u8 = 1;
pub const OP_REMOVE: u8 = 2;

// ─── Wire Field Kinds ────────────────────────────────────────────────────────

pub const KIND_I32: u8 = 1;
pub const KIND_F32: u8 = 2;
pub const KIND_BOOL: u8 = 3;
pub const KIND_STR: u8 = 4;

// ─── Envelope Message Tags ───────────────────────────────────────────────────

pub const TAG_STATE: u8 = 1;
pub const TAG_MESSAGE: u8 = 2;
pub const TAG_STATE_TIMED: u8 = 3;
