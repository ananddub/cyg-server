//! Backend webhook ("database hook") settings.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct WebhookConfig {
    /// `http://` or `https://` endpoint receiving room requests. Empty disables them.
    pub url: String,
    /// Key of the request signature.
    pub secret: String,
    #[default = 5000]
    pub timeout_ms: u64,
    /// Requests in progress at once.
    #[default = 64]
    pub max_in_flight: usize,
}

impl WebhookConfig {
    pub fn clamp(&mut self) {
        self.timeout_ms = self.timeout_ms.clamp(100, 60_000);
        self.max_in_flight = self.max_in_flight.clamp(1, 1024);
    }
}
