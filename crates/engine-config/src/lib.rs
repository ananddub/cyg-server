//! Configuration schemas, layered TOML/Env loaders, key rotation, and secret auditing.

pub mod auth;
pub mod backend_ws;
pub mod control;
pub mod game;
pub mod lifecycle;
pub mod limits;
pub mod loader;
pub mod maps;
pub mod netcode;
pub mod security;
pub mod tls;
pub mod transports;
pub mod watchdog;
pub mod webhook;

pub use control::{AgonesConfig, ControlConfig, QuotaConfig, QuotaScope, SessionConfig};
pub use auth::AuthConfig;
pub use backend_ws::BackendWsConfig;
pub use webhook::WebhookConfig;
pub use game::{DEV_SEAT_SECRET, FeaturesConfig, GameConfig, RoomVariantDef, Runtime};
pub use lifecycle::LifecycleConfig;
pub use limits::LimitsConfig;
pub use loader::{ConfigError, SharedConfig, load_config, parse_config, reload_shared, shared_config};
pub use maps::{BootMaps, MapAsset, MapFormat};
pub use netcode::{AoiConfig, NetcodeConfig, RollbackConfig};
pub use security::{
    CURRENT_KEY_ID, PREVIOUS_KEY_ID, Rotation, SecretIssue, audit_secrets, constant_time_eq,
};
pub use tls::TlsConfig;
pub use transports::{Lane, TransportsConfig};
pub use watchdog::WatchdogConfig;

/// Centralized engine compile-time constants re-exported through config.
pub use engine_constants as constants;

#[cfg(test)]
mod tests;
