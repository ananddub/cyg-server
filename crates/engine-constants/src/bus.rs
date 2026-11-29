//! Engine Bus channel capacities, buffer limits, and frame boundaries.

/// Maximum allowable raw client input frame size in bytes.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// Bound for command channel buffer capacity.
pub const COMMAND_CAP: usize = 4096;

/// Bound for webhook reply/request channel buffer capacity.
pub const WEBHOOK_CAP: usize = 4096;

/// Bound for backend WebSocket outbox/inbox channel buffer capacity.
pub const BACKEND_CAP: usize = 4096;

/// Soft limit for delta broadcast backlog before backpressure kicks in.
pub const DELTA_SOFT_LIMIT: usize = 65_536;

/// Hard limit for delta broadcast backlog before dropping.
pub const DELTA_HARD_LIMIT: usize = 262_144;

/// Capacity for room status broadcast channel.
pub const STATUS_CAP: usize = 8;

/// Capacity for hot-reload event channel.
pub const RELOAD_CAP: usize = 4;

/// Capacity for map reload event channel.
pub const MAP_RELOAD_CAP: usize = 8;

/// Capacity for shared settings update channel.
pub const SETTINGS_CAP: usize = 8;

/// Capacity for generic room event channel.
pub const EVENT_CAP: usize = 256;

/// Capacity for matchmaking ticket channel.
pub const MATCH_CAP: usize = 64;

/// Capacity for snapshot broadcast channel.
pub const SNAPSHOT_CAP: usize = 8;

/// Capacity for data fetch request channel.
pub const FETCH_CAP: usize = 8;

/// Capacity for ownership transfer channel.
pub const OWNERSHIP_CAP: usize = 32;

/// Capacity for seat reservation channel.
pub const SEAT_CAP: usize = 256;

/// Capacity for telemetry statistics channel.
pub const STAT_CAP: usize = 512;

/// Capacity for voice command channel.
pub const VOICE_CMD_CAP: usize = 512;
