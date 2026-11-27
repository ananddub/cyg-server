//! Network protocol, MTU, congestion control, and wire stream constants.

use std::time::Duration;

/// Standard safe UDP payload MTU limit in bytes across public internet routes without IP fragmentation.
pub const DEFAULT_MAX_PACKET_BYTES: usize = 1200;

/// Conservative IP + UDP header byte overhead (20 bytes IPv4 + 8 bytes UDP).
pub const IP_UDP_HEADER_OVERHEAD_BYTES: usize = 28;

/// Estimated preamble byte overhead for sequence numbers, tick counters, and length prefixes.
pub const BATCH_PREAMBLE_BYTES: usize = 16;

/// Conservative safety margin in bytes to guarantee packets never exceed MTU.
pub const SAFETY_MARGIN_BYTES: usize = 16;

/// Default maximum number of entity updates per packet.
pub const DEFAULT_MAX_ENTITIES_PER_PACKET: usize = 64;

// ─── AIMD / RFC 9002 Congestion Control ──────────────────────────────────────

/// Initial congestion window in packets during Slow Start.
pub const INITIAL_CWND_PACKETS: usize = 4;

/// Absolute minimum congestion window in packets (RFC 9002 minimum).
pub const MIN_CWND_PACKETS: usize = 2;

/// Maximum allowable congestion window in packets to avoid queue bloat.
pub const MAX_CWND_PACKETS: usize = 256;

/// Initial slow start threshold in packets before switching to congestion avoidance.
pub const INITIAL_SSTHRESH_PACKETS: usize = 64;

/// Multiplicative decrease backoff factor on packet loss (RFC 9002 / Gaffer AIMD: 0.5 = 50%).
pub const AIMD_BACKOFF_FACTOR: f32 = 0.5;

/// Additive increase packets per round-trip time in Congestion Avoidance mode.
pub const AIMD_ADDITIVE_INCREASE_PACKETS: usize = 1;

/// Initial guessed retransmission timeout (RTO) in milliseconds before first RTT sample.
pub const INITIAL_RTO_MS: f32 = 50.0;

/// Minimum allowable RTO clamp in milliseconds.
pub const MIN_RTO_MS: f32 = 10.0;

/// Maximum allowable RTO clamp in milliseconds.
pub const MAX_RTO_MS: f32 = 1000.0;

/// Gaffer RTT spike threshold in milliseconds triggering early backoff before packet loss.
pub const RTT_SPIKE_THRESHOLD_MS: f32 = 250.0;

/// Gaffer RTT spike relative factor: current RTT must exceed smoothed RTT by this multiplier.
pub const RTT_SPIKE_FACTOR: f32 = 1.5;

/// Gaffer RTT spike baseline offset in milliseconds.
pub const RTT_SPIKE_OFFSET_MS: f32 = 50.0;

// ─── Bitstream Quantization ──────────────────────────────────────────────────

/// Default bits allocated for quantized float range.
pub const DEFAULT_FLOAT_QUANTIZED_BITS: u32 = 14;

/// Default position min bound in meters for world coordinates.
pub const DEFAULT_WORLD_POS_MIN: f32 = -1000.0;

/// Default position max bound in meters for world coordinates.
pub const DEFAULT_WORLD_POS_MAX: f32 = 1000.0;

// ─── Transport Server Tokens & Limits ────────────────────────────────────────

pub const UDP_TOKEN_ID: usize = 0;
pub const WS_LISTENER_TOKEN_ID: usize = 1;
pub const WS_PEER_TOKEN_BASE: usize = 16;
pub const WS_MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const WS_MAX_WRITE_BUFFER_BYTES: usize = 1024 * 1024;
pub const QUIC_MAX_STREAM_MESSAGE: usize = 64 * 1024;
pub const NET_STATS_INTERVAL: Duration = Duration::from_secs(1);
