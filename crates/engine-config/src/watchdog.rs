//! Simulation loop watchdog and stall-detection settings.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct WatchdogConfig {
    /// Enable simulation stall detection.
    #[default = true]
    pub enabled: bool,
    /// Maximum allowed budget in milliseconds for a single simulation tick before triggering.
    #[default = 500]
    pub tick_budget_ms: u64,
    /// Number of WASM/loop epoch deadlines per tick budget.
    #[default = 4]
    pub epoch_deadline_ticks: u64,
}

impl WatchdogConfig {
    pub fn clamp(&mut self) {
        self.tick_budget_ms = self.tick_budget_ms.clamp(250, 60_000);
        self.epoch_deadline_ticks = self.epoch_deadline_ticks.clamp(1, 64);
    }

    pub fn epoch_period(&self) -> Duration {
        let micros = (self.tick_budget_ms.saturating_mul(1_000)) / self.epoch_deadline_ticks.max(1);
        Duration::from_micros(micros.max(1_000))
    }
}
