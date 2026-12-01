//! Top-level server boot and runtime error types.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("configuration error: {0}")]
    Config(#[from] engine_config::ConfigError),

    #[error("wasm runtime error: {0}")]
    Wasm(#[from] engine_wasm::WasmError),

    #[error("network error: {0}")]
    Net(#[from] engine_net::NetError),

    #[error("manager error: {0}")]
    Manager(#[from] engine_manager::ManagerError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("the system has no randomness for keys")]
    NoRandomness,

    #[error("tls needs both tls.cert_file and tls.key_file")]
    TlsIncomplete,

    #[error("auth.required needs auth.jwt_secret")]
    AuthSecretMissing,

    #[error("webhook.url must be an http:// or https:// URL")]
    InvalidWebhookUrl,

    #[error("invalid control.public_ip: {0:?}")]
    InvalidPublicIp(String),

    #[error("invalid bind address: {0:?}")]
    InvalidBindAddress(String),

    #[error("security audit failed with {0} weak/placeholder secret(s) on public bind")]
    SecurityAudit(usize),
}
