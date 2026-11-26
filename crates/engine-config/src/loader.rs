//! Layered configuration loading via Figment (Defaults -> TOML -> Env) and lock-free hot reload.

use std::path::Path;
use std::sync::Arc;

use arc_swap::ArcSwap;
use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use thiserror::Error;

use crate::game::GameConfig;

/// Lock-free hot-reloadable configuration handle.
pub type SharedConfig = Arc<ArcSwap<GameConfig>>;

/// Wrap a [`GameConfig`] in a lock-free [`SharedConfig`] handle.
pub fn shared_config(cfg: GameConfig) -> SharedConfig {
    Arc::new(ArcSwap::from_pointee(cfg))
}

/// Reload config from disk/env and atomically swap it into [`SharedConfig`].
pub fn reload_shared(shared: &SharedConfig, path: Option<&Path>) -> Result<(), ConfigError> {
    let next = load_config(path)?;
    shared.store(Arc::new(next));
    Ok(())
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("config file not found: {0}")]
    FileNotFound(String),
    #[error("failed to parse configuration: {0}")]
    Figment(#[from] Box<figment::Error>),
}

/// Load [`GameConfig`] by layering:
/// 1. Built-in defaults
/// 2. Optional TOML file (if provided)
/// 3. Environment variables prefixed with `CYG_` (nested via `__`, e.g. `CYG_WATCHDOG__ENABLED=false`)
pub fn load_config(path: Option<&Path>) -> Result<GameConfig, ConfigError> {
    let mut figment = Figment::from(Serialized::defaults(GameConfig::default()));

    if let Some(p) = path {
        if !p.exists() {
            return Err(ConfigError::FileNotFound(p.display().to_string()));
        }
        figment = figment.merge(Toml::file(p));
    }

    figment = figment.merge(Env::prefixed("CYG_").split("__"));

    let mut cfg: GameConfig = figment.extract().map_err(Box::new)?;
    cfg.clamp();
    Ok(cfg)
}

/// Parse [`GameConfig`] directly from an in-memory TOML string layered over defaults.
pub fn parse_config(toml_str: &str) -> Result<GameConfig, ConfigError> {
    let mut cfg: GameConfig = Figment::from(Serialized::defaults(GameConfig::default()))
        .merge(Toml::string(toml_str))
        .extract()
        .map_err(Box::new)?;
    cfg.clamp();
    Ok(cfg)
}
