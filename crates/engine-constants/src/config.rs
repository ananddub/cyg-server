//! Engine configuration keys, secret labels, and lifecycle defaults.

/// Label for currently active signing key.
pub const CURRENT_KEY_ID: &str = "current";

/// Label for previous signing key during rotation.
pub const PREVIOUS_KEY_ID: &str = "previous";

/// Maximum allowable maintenance/lifecycle window in seconds (7 days).
pub const MAX_WINDOW_SECONDS: u64 = 7 * 24 * 60 * 60;

/// Default development fallback seat authorization secret.
pub const DEV_SEAT_SECRET: &str = "cyg-dev-seat-secret";
