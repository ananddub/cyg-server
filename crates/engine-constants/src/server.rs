//! Multi-tenant server orchestration, session timeouts, and rate limits.

use std::time::Duration;

/// Default authoritative room tick rate in Hz.
pub const DEFAULT_TICK_RATE: u32 = 60;

/// Default seat reservation time-to-live before expiration in milliseconds.
pub const DEFAULT_SEAT_TTL_MS: u64 = 15_000;

/// Default seat reservation TTL duration.
pub const DEFAULT_SEAT_TTL: Duration = Duration::from_millis(DEFAULT_SEAT_TTL_MS);

/// Number of lobby events preserved in the replay log for `?since=`.
pub const LOBBY_HISTORY_SIZE: usize = 1024;

/// Default maximum client create requests per second (rate limit bucket).
pub const DEFAULT_CREATE_RPS: u32 = 100;

/// Default burst capacity for room creation requests.
pub const DEFAULT_CREATE_BURST: u32 = 200;

/// Largest allowable join options JSON body in bytes.
pub const MAX_JOIN_OPTIONS_BYTES: usize = 4 * 1024;

/// Maximum number of unique IP addresses tracked in rate limit cache.
pub const MAX_TRACKED_ADDRESSES: usize = 16 * 1024;

/// Maximum allowable token length for authentication in bytes.
pub const MAX_TOKEN_LEN: usize = 8 * 1024;

/// Tolerated clock leeway in seconds for JWT expiration validation.
pub const AUTH_CLOCK_LEEWAY_SECS: u64 = 5;

/// Default watchdog epoch check period in milliseconds.
pub const DEFAULT_WATCHDOG_PERIOD_MS: u64 = 5;

/// Default watchdog epoch check period duration.
pub const DEFAULT_WATCHDOG_PERIOD: Duration = Duration::from_millis(DEFAULT_WATCHDOG_PERIOD_MS);

// ─── Input Command Backlog Limits ────────────────────────────────────────────

pub const MAX_COMMAND_BACKLOG: usize = 32;
pub const TARGET_COMMAND_BACKLOG: usize = 2;
pub const MAX_COMMAND_CREDIT: u32 = 8;
pub const MAX_COMMANDS_PER_TICK: usize = 4;

// ─── Webhook & Matchmaking Bounds ────────────────────────────────────────────

pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
pub const WEBHOOK_POLL_INTERVAL: Duration = Duration::from_millis(5);
pub const BACKEND_POLL_INTERVAL: Duration = WEBHOOK_POLL_INTERVAL;
pub const DEFAULT_GROUP_SIZE: usize = 2;
pub const DEFAULT_MAX_WAIT_TICKS: u64 = 1280;
pub const DEFAULT_MATCH_ROOM: &str = "match";
pub const MATCH_SEAT_TTL_MS: u64 = 15_000;
pub const MAX_CONSECUTIVE_TRAPS: u32 = 3;
pub const WEBHOOK_SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

// ─── Transport Close Codes & Lifecycle ───────────────────────────────────────

pub const CLOSE_CONSENTED: u16 = 4000;
pub const CLOSE_KICKED: u16 = 4001;
pub const CLOSE_GOING_AWAY: u16 = 1001;
pub const CLOSE_REFUSED: u16 = 1008;
pub const CLOSE_FAILED: u16 = 1011;

pub const MAX_PENDING_POSITIONS: usize = 4096;
pub const MAX_PING_BYTES: usize = 16;
pub const GC_INTERVAL_MS: u64 = 5_000;
pub const FAREWELL_COPIES: usize = 3;
pub const PROBE_CHECK_MS: u64 = 7;
pub const RX_BATCH: usize = 32;
pub const MAX_QUEUED_MESSAGES: usize = 32;
pub const REFUSED_RETRY_MS: u64 = 1_000;
pub const UNBOUND_IDLE_TIMEOUT_MS: u64 = 10_000;
pub const PROBE_GIVE_UP_MS: u64 = 10_000;
pub const RTT_REPORT_INTERVAL_MS: u64 = 250;
pub const NET_MAX_HANDSHAKES: usize = 4_096;
pub const HANDSHAKE_TTL_MS: u64 = 10_000;
pub const KICK_BAN_MS: u64 = 5_000;
pub const RTT_WINDOW: usize = 8;
