//! Player authentication settings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthConfig {
    /// HS256 secret shared with your login service. Empty disables token checks.
    pub jwt_secret: String,
    /// Refuse matchmaking without a valid token. Implies `require_seat_ticket`.
    pub required: bool,
}
