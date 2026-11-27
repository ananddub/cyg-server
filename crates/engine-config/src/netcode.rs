//! Netcode settings: Area of Interest (AOI) spatial filtering and Rollback history.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct AoiConfig {
    /// Enable spatial interest filtering so clients only receive nearby entities.
    #[default = false]
    pub enabled: bool,
    /// Spatial hash grid cell size in world units.
    #[default = 32.0]
    pub cell_size: f32,
    /// Maximum view radius around each player in world units.
    #[default = 128.0]
    pub view_radius: f32,
}

impl AoiConfig {
    pub fn clamp(&mut self) {
        self.cell_size = self.cell_size.clamp(1.0, 4096.0);
        self.view_radius = self.view_radius.clamp(1.0, 16_384.0);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct RollbackConfig {
    /// Enable lag-compensation / state rollback history.
    #[default = true]
    pub enabled: bool,
    /// Number of past ticks retained in the rewind ring buffer.
    #[default = 64]
    pub history_ticks: u32,
    /// How far behind the server clients draw other players, added to the round
    /// trip when rewinding, for clients that do not say. A room may set it per
    /// player.
    #[default = 0]
    pub interpolation_ms: u32,
    /// Largest view delay believed from a client; `0` ignores their reports.
    #[default = 200]
    pub max_view_delay_ms: u32,
    /// Furthest a player is rewound, whatever their round trip and delay say.
    #[default = 500]
    pub max_rewind_ms: u32,
}

impl RollbackConfig {
    pub fn clamp(&mut self) {
        self.history_ticks = self.history_ticks.clamp(1, 256);
        self.max_rewind_ms = self.max_rewind_ms.min(2_000);
        self.interpolation_ms = self.interpolation_ms.min(1_000);
        self.max_view_delay_ms = self.max_view_delay_ms.min(1_000);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetcodeConfig {
    pub aoi: AoiConfig,
    pub rollback: RollbackConfig,
}

impl NetcodeConfig {
    pub fn clamp(&mut self) {
        self.aoi.clamp();
        self.rollback.clamp();
    }
}
