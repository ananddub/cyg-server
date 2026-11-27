//! Engine Core simulation limits, rewind bounds, and timing constants.

/// Maximum number of rewind entities tracked in core history buffer.
pub const MAX_REWIND_ENTITIES: usize = 8_192;

/// Maximum number of hitboxes supported per entity in core rewind.
pub const MAX_HITBOXES: usize = 16;

/// Maximum number of static collision walls supported in core physics.
pub const MAX_WALLS: usize = 4_096;

/// Number of stale ticks beyond which historical state samples are expired.
pub const STALE_TICKS: f32 = 2.5;
