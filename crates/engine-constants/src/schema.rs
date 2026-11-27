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
