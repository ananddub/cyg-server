//! Root GameConfig schema and room variant definitions.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;
use strum::{AsRefStr, Display, EnumString};

use crate::auth::AuthConfig;
use crate::backend_ws::BackendWsConfig;
use crate::control::ControlConfig;
use crate::lifecycle::LifecycleConfig;
use crate::limits::LimitsConfig;
use crate::maps::BootMaps;
use crate::netcode::NetcodeConfig;
use crate::security::Rotation;
use crate::tls::TlsConfig;
use crate::transports::TransportsConfig;
use crate::watchdog::WatchdogConfig;
use crate::webhook::WebhookConfig;

pub use engine_constants::config::DEV_SEAT_SECRET;

/// Supported guest logic runtimes compiled to WASM or native.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    Default,
    Display,
    AsRefStr,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
pub enum Runtime {
    #[serde(alias = "assemblyscript", alias = "as", alias = "ts")]
    #[strum(serialize = "assemblyscript", to_string = "assemblyscript")]
    AssemblyScript,
    C,
    #[serde(alias = "c++", alias = "cxx")]
    Cpp,
    #[default]
    #[serde(alias = "rs")]
    Rust,
    #[serde(alias = "csharp", alias = "cs", alias = "c#", alias = "dotnet")]
    #[strum(serialize = "csharp", to_string = "csharp")]
    CSharp,
    Lua,
}

/// Named room variant template (e.g. `[rooms.duo]`, `[rooms.battle_royale]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomVariantDef {
    /// Override max clients for this room type.
    pub max_clients: Option<u32>,
    /// Override tick rate for this room type.
    pub tick_rate: Option<u32>,
    /// Matchmaking option keys used to group players into matching rooms.
    pub filter_by: Vec<String>,
    /// Order in which `joinOrCreate` / `join` fill rooms: `"clients:desc"`,
    /// `"clients:asc"` or `"<metadata key>:asc|desc"`. Oldest first by default.
    pub sort_by: Vec<String>,
    /// Default options passed to room `on_create`.
    pub options: BTreeMap<String, serde_json::Value>,
}

/// Optional per-room subsystems; disabled by default so unused rooms allocate zero Rapier/spatial/rewind memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeaturesConfig {
    pub spatial_2d: bool,
    pub spatial_3d: bool,
    pub physics_2d: bool,
    pub physics_3d: bool,
    pub rewind: bool,
    pub nav_2d: bool,
    pub voice: bool,
}

/// Master server configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct GameConfig {
    #[default = "cyg-server"]
    pub name: String,
    #[default = 8080]
    pub port: u16,
    #[default = 3000]
    pub web_port: u16,
    pub runtime: Runtime,
    /// Server simulation frequency in Hz (e.g. 60 or 128).
    #[default = 60]
    pub tick_rate: u32,
    /// Cap on state broadcast frequency in Hz (0 = every tick).
    #[default = 0]
    pub patch_rate: u32,
    /// Default max players per room.
    #[default = 64]
    pub max_clients: u32,
    /// Maximum concurrent rooms on this node.
    #[default = 1000]
    pub max_rooms: u32,
    /// Maximum incoming messages per second per client.
    #[default = 120]
    pub max_messages_per_second: u32,
    /// Path to compiled WASM game module.
    #[default(PathBuf::from("game.wasm"))]
    pub wasm_module: PathBuf,
    /// Use Wasmtime pooling allocator for bounded memory reuse.
    #[default = true]
    pub wasm_pooling: bool,
    /// Guest linear-memory cap in MiB when `wasm_pooling` is enabled.
    #[default = 16]
    pub wasm_max_memory_mb: u32,
    /// Phase staggering slots to spread room ticks evenly across the interval (1 = off).
    #[default = 1]
    pub tick_stagger: u32,
    /// Batch incoming player inputs per tick before `on_tick`.
    #[default = true]
    pub input_coalesce: bool,
    /// Re-deliver last input frame if a connected peer skips a tick.
    #[default = false]
    pub idle_input_hold: bool,
    /// Seat ticket HMAC signing secret.
    #[default(DEV_SEAT_SECRET.to_string())]
    pub seat_secret: String,
    /// Refuse peers that do not present a matchmaking seat token
    /// (`CYG_REQUIRE_SEAT_TICKET=true`).
    #[default = false]
    pub require_seat_ticket: bool,
    /// Ignore raw UDP that is not encrypted. Clients get their keys from
    /// matchmaking, so serve that over TLS.
    #[default = false]
    pub require_udp_encryption: bool,
    pub limits: LimitsConfig,
    pub tls: TlsConfig,
    pub auth: AuthConfig,
    pub webhook: WebhookConfig,
    pub backend_ws: BackendWsConfig,

    pub transports: TransportsConfig,
    pub watchdog: WatchdogConfig,
    pub lifecycle: LifecycleConfig,
    pub netcode: NetcodeConfig,
    pub features: FeaturesConfig,
    pub control: ControlConfig,
    pub maps: BootMaps,
    pub rotation: Rotation,
    pub rooms: BTreeMap<String, RoomVariantDef>,
}

impl GameConfig {
    /// Serialize this config as pretty TOML (useful for generating default `config.toml`).
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// Operator patch-interval cap in milliseconds (0 = uncapped).
    pub fn patch_rate_ms(&self) -> u32 {
        if self.patch_rate == 0 {
            0
        } else {
            1000 / self.patch_rate.max(1)
        }
    }

    /// Normalize and clamp all numeric bounds to safe operational ranges.
    pub fn clamp(&mut self) {
        if self.name.trim().is_empty() {
            self.name = "cyg-server".to_string();
        }
        self.tick_rate = self.tick_rate.clamp(10, 240);
        if self.patch_rate > 0 {
            self.patch_rate = self.patch_rate.clamp(1, self.tick_rate);
        }
        self.max_clients = self.max_clients.clamp(1, 10_000);
        self.max_rooms = self.max_rooms.clamp(1, 100_000);
        self.max_messages_per_second = self.max_messages_per_second.clamp(10, 10_000);
        self.wasm_max_memory_mb = self.wasm_max_memory_mb.clamp(1, 4096);
        self.tick_stagger = self.tick_stagger.clamp(1, 64);

        self.transports.clamp();
        self.watchdog.clamp();
        self.lifecycle.clamp();
        self.netcode.clamp();
        self.control.clamp();
        self.webhook.clamp();
        self.backend_ws.clamp();

        for variant in self.rooms.values_mut() {
            if let Some(ref mut mc) = variant.max_clients {
                *mc = (*mc).clamp(1, 10_000);
            }
            if let Some(ref mut tr) = variant.tick_rate {
                *tr = (*tr).clamp(10, 240);
            }
        }
    }
}
