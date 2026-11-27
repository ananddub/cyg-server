pub const COMMAND_CAP: usize = 4096;
pub const WEBHOOK_CAP: usize = 4096;

/// Queued outbound frames beyond which unreliable ones are shed.
pub const DELTA_SOFT_LIMIT: usize = 65_536;
/// Queued outbound frames beyond which everything is shed to protect memory.
pub const DELTA_HARD_LIMIT: usize = 262_144;
pub const STATUS_CAP: usize = 8;

pub const RELOAD_CAP: usize = 4;

pub const MAP_RELOAD_CAP: usize = 8;

pub const SETTINGS_CAP: usize = 8;

pub const EVENT_CAP: usize = 256;

pub const MATCH_CAP: usize = 64;

pub const SNAPSHOT_CAP: usize = 8;

pub const FETCH_CAP: usize = 8;

pub const OWNERSHIP_CAP: usize = 32;

pub const SEAT_CAP: usize = 256;

pub const STAT_CAP: usize = 512;

pub const VOICE_CMD_CAP: usize = 512;
