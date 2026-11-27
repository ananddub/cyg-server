//! Control plane, Agones sidecar, HTTP rate quotas, and session/database config.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

use crate::game::DEV_SEAT_SECRET;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaScope {
    pub cap: u32,
    pub period_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct QuotaConfig {
    #[default = true]
    pub enabled: bool,
    #[default = true]
    pub exempt_console: bool,
    #[default = 60]
    pub player_rps: u32,
    #[default = 120]
    pub player_burst: u32,
    #[default(default_scopes())]
    pub scopes: BTreeMap<String, QuotaScope>,
    #[default(QuotaScope { cap: 60, period_secs: 60 })]
    pub fallback: QuotaScope,
}

fn default_scopes() -> BTreeMap<String, QuotaScope> {
    BTreeMap::from([
        ("login".to_string(), QuotaScope { cap: 20, period_secs: 300 }),
        ("channel.send".to_string(), QuotaScope { cap: 60, period_secs: 60 }),
        ("storage.write".to_string(), QuotaScope { cap: 50, period_secs: 300 }),
        ("webhook.retry".to_string(), QuotaScope { cap: 30, period_secs: 60 }),
    ])
}

impl QuotaConfig {
    pub fn window(&self, scope: &str) -> QuotaScope {
        self.scopes.get(scope).copied().unwrap_or(self.fallback)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct AgonesConfig {
    #[default = false]
    pub enabled: bool,
    #[default = 9358]
    pub http_port: u16,
    #[default = 2000]
    pub health_interval_ms: u64,
    #[default = "127.0.0.1"]
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct SessionConfig {
    pub database_endpoint: String,
    #[default = "cyg"]
    pub database_ns: String,
    #[default = "cyg"]
    pub database_db: String,
    pub database_user: String,
    pub database_pass: String,
    #[default = 64]
    pub database_memtable_mib: u64,
    #[default = 32]
    pub database_cache_mib: u64,
    #[default = "defaultsigningkey"]
    pub signing_key: String,
    #[default = "defaultrefreshsigningkey"]
    pub refresh_signing_key: String,
    #[default = "defaultkey"]
    pub server_key: String,
    #[default = 60]
    pub token_expiry_secs: i64,
    #[default = 3_600]
    pub refresh_expiry_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct ControlConfig {
    #[default = true]
    pub enabled: bool,
    #[default = "127.0.0.1"]
    pub bind_addr: String,
    /// Explicit dev opt-in: allow placeholder secrets even on non-loopback bind.
    #[default = false]
    pub dev_mode: bool,
    /// Browser origins allowed to call the HTTP API (`"*"` allows any).
    #[default(vec!["*".to_string()])]
    pub cors_origins: Vec<String>,
    #[default = 8081]
    pub api_port: u16,
    #[default = 4]
    pub workers: usize,
    #[default = 120]
    pub seat_ttl_secs: u64,
    #[default(DEV_SEAT_SECRET.to_string())]
    pub seat_secret: String,
    #[default = 100]
    pub rate_limit_rps: u32,
    #[default = 200]
    pub rate_limit_burst: u32,
    #[default = 10]
    pub auth_rate_limit_burst: u32,
    pub agones: AgonesConfig,
    pub quotas: QuotaConfig,
    pub session: SessionConfig,
}

impl ControlConfig {
    pub fn clamp(&mut self) {
        self.workers = self.workers.clamp(1, 128);
        self.seat_ttl_secs = self.seat_ttl_secs.clamp(5, 3600);
        self.agones.health_interval_ms = self.agones.health_interval_ms.clamp(250, 60_000);
    }
}
