//! WebRTC DataChannel and reliable virtual UDP protocol framing constants.

/// Maximum MTU frame payload size in bytes.
pub const MAX_FRAME: usize = 1200;

/// Number of unacknowledged packets allowed in the sliding send window.
pub const SEND_WINDOW: u16 = 32;

/// Maximum size of the reliable resend backlog buffer.
pub const MAX_BACKLOG: usize = 1024;

/// Timer granularity for periodic ack / resend checks in milliseconds.
pub const TIMER_GRANULARITY_MS: f64 = 10.0;

/// Maximum backoff cap for retransmission timers in milliseconds.
pub const MAX_BACKOFF_MS: u64 = 1_000;

/// Default maximum retry attempts before declaring a reliable connection dead.
pub const DEFAULT_MAX_RETRIES: u8 = 10;

/// Heartbeat ping nonce sentinel.
pub const HEARTBEAT_NONCE: u32 = u32::MAX;

/// Clock synchronization nonce mask.
pub const CLOCK_NONCE: u32 = 0xC100_0000;

/// Timeout for giving up on an in-flight packet gap in milliseconds.
pub const GAP_TIMEOUT_MS: u64 = 8_000;

// ─── Fragmentation ───────────────────────────────────────────────────────────

/// Maximum fragments allowed per fragmented message.
pub const MAX_FRAGMENTS: u16 = 64;

/// Time-to-live for incomplete fragment assemblies in milliseconds.
pub const FRAGMENT_TTL_MS: u64 = 2_000;

/// Maximum pending fragmented messages in assembly buffer.
pub const MAX_PENDING_MESSAGES: usize = 64;

// ─── Input & Commands ────────────────────────────────────────────────────────

/// Maximum allowable raw size for a single user command payload in bytes.
pub const MAX_COMMAND_BYTES: usize = 128;

/// Maximum number of user commands bundled in a single network frame.
pub const MAX_COMMANDS_PER_FRAME: usize = 8;

// ─── Quantization ────────────────────────────────────────────────────────────

/// Multiplier scale for float quantization.
pub const LEN_SCALE: f32 = 16.0;

/// Multiplier scale for angle quantization.
pub const ANGLE_SCALE: f32 = 32768.0;

// ─── Encrypted UDP Envelope Constants ────────────────────────────────────────

pub const SECURE_HELLO: u8 = 12;
pub const SECURE_WELCOME: u8 = 13;
pub const SECURE_DATA: u8 = 14;

pub const VERSION: u8 = 1;
pub const KEY_BYTES: usize = 32;
pub const RANDOM_BYTES: usize = 16;
pub const MAC_BYTES: usize = 32;
pub const TAG_BYTES: usize = 16;
pub const NONCE_BYTES: usize = 12;
pub const DATA_HEADER_BYTES: usize = 9;
pub const SECURE_OVERHEAD_BYTES: usize = DATA_HEADER_BYTES + TAG_BYTES;

pub const HELLO_HEADER_BYTES: usize = 2 + RANDOM_BYTES + 2;
pub const WELCOME_LEN_BYTES: usize = 1 + 2 * RANDOM_BYTES + MAC_BYTES;
pub const MAX_TOKEN_BYTES: usize = 200;
pub const MAX_TICKET_BYTES: usize = NONCE_BYTES + KEY_BYTES + MAX_TOKEN_BYTES + TAG_BYTES;
pub const REPLAY_WINDOW_SIZE: u64 = 128;

pub const TICKET_CONTEXT: &[u8] = b"cyg-udp-ticket";
pub const HELLO_CONTEXT: &[u8] = b"cyg-udp-hello";
pub const WELCOME_CONTEXT: &[u8] = b"cyg-udp-welcome";
