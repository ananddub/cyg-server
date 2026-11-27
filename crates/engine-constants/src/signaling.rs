//! WebRTC Signaling quotas, buffer caps, and timeouts.

use std::time::Duration;

/// Maximum number of concurrent TLS handshakes.
pub const MAX_HANDSHAKES: usize = 1_024;

/// Timeout for completing a TLS handshake.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum allowable length for signaling peer IDs.
pub const MAX_ID_LEN: usize = 64;

/// Maximum allowable size for a single WebRTC signaling message payload.
pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;

/// Maximum number of simultaneous signaling peers tracked by server.
pub const MAX_SIGNAL_PEERS: usize = 10_000;

/// Channel capacity for server-side signaling message sink.
pub const SERVER_SINK_CAPACITY: usize = 1024;
