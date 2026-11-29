//! Schema descriptors, snapshot history, priority accumulator, and dirty tracking.

/// Default snapshot history ring buffer capacity in ticks (64 ticks ~ 1.06s at 60Hz).
pub const DEFAULT_SNAPSHOT_HISTORY_CAPACITY: usize = 64;

/// Maximum dirty fields tracked in a single zero-allocation DirtyMask (hardware 64-bit word).
pub const MAX_DIRTY_FIELDS: usize = 64;

/// Priority weight assigned to client's owned avatar ensuring guaranteed first-slot delivery.
pub const OWNER_ENTITY_PRIORITY: f32 = 1_000_000.0;

/// Priority weight assigned to actively interacting entities (Gaffer Katamari model).
pub const INTERACTING_ENTITY_PRIORITY: f32 = 100.0;

/// Priority weight assigned to idle / at-rest entities.
pub const IDLE_ENTITY_PRIORITY: f32 = 1.0;

/// Hard cap on decompressed snapshot size.
///
/// The LZ4 4-byte size prefix is untrusted whenever a payload can come from a
/// remote peer: `decompress_snapshot` validates the declared size against this
/// constant *before* allocating, because lz4_flex's `decompress_size_prepended`
/// would otherwise reserve up to `u32::MAX` (~4 GiB) of heap from a handful of
/// crafted input bytes (memory-amplification DoS).
pub const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
