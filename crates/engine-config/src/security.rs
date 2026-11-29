//! Key rotation helpers and boot-time secret strength auditing.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

use crate::game::{DEV_SEAT_SECRET, GameConfig};

pub use engine_constants::config::{CURRENT_KEY_ID, PREVIOUS_KEY_ID};

/// Constant-time string comparison for server-issued secrets.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct Rotation {
    #[default(CURRENT_KEY_ID.to_string())]
    pub signing_key_id: String,
    #[default(PREVIOUS_KEY_ID.to_string())]
    pub previous_signing_key_id: String,
    pub previous_signing_key: String,
    pub previous_refresh_signing_key: String,
    pub previous_server_key: String,
    pub previous_seat_secret: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretIssue {
    pub field: &'static str,
    pub reason: &'static str,
}

fn is_loopback_bind(addr: &str) -> bool {
    let a = addr.trim();
    a == "127.0.0.1" || a == "localhost" || a == "::1"
}

fn is_loopback_ws_url(url: &str) -> bool {
    let Some(rest) = url.trim().strip_prefix("ws://") else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    is_loopback_bind(host)
}

fn is_weak_or_placeholder(secret: &str) -> bool {
    let s = secret.trim();
    s.len() < 16
        || s == DEV_SEAT_SECRET
        || s == "defaultsigningkey"
        || s == "defaultrefreshsigningkey"
        || s == "defaultkey"
}

/// Audit secrets when binding to a non-loopback address without `dev_mode`.
pub fn audit_secrets(cfg: &GameConfig) -> Vec<SecretIssue> {
    if cfg.control.dev_mode || is_loopback_bind(&cfg.control.bind_addr) {
        return Vec::new();
    }

    let mut issues = Vec::new();
    let checks = [
        ("seat_secret", cfg.seat_secret.as_str()),
        ("control.seat_secret", cfg.control.seat_secret.as_str()),
        ("control.session.signing_key", cfg.control.session.signing_key.as_str()),
        ("control.session.refresh_signing_key", cfg.control.session.refresh_signing_key.as_str()),
        ("control.session.server_key", cfg.control.session.server_key.as_str()),
    ];

    // Unset means token checks are off; a short secret would be guessable.
    if !cfg.auth.jwt_secret.is_empty() && is_weak_or_placeholder(&cfg.auth.jwt_secret) {
        issues.push(SecretIssue {
            field: "auth.jwt_secret",
            reason: "placeholder or shorter than 16 chars on non-loopback bind",
        });
    }

    if !cfg.webhook.url.is_empty() && is_weak_or_placeholder(&cfg.webhook.secret) {
        issues.push(SecretIssue {
            field: "webhook.secret",
            reason: "placeholder or shorter than 16 chars on non-loopback bind",
        });
    }

    if cfg.backend_ws.enabled() && is_weak_or_placeholder(&cfg.backend_ws.secret) {
        issues.push(SecretIssue {
            field: "backend_ws.secret",
            reason: "placeholder or shorter than 16 chars on non-loopback bind",
        });
    }

    if cfg.backend_ws.enabled()
        && cfg.backend_ws.url.trim().starts_with("ws://")
        && !is_loopback_ws_url(&cfg.backend_ws.url)
    {
        issues.push(SecretIssue {
            field: "backend_ws.url",
            reason: "plain ws:// to non-loopback host on non-loopback bind",
        });
    }

    for (field, val) in checks {
        if is_weak_or_placeholder(val) {
            issues.push(SecretIssue {
                field,
                reason: "placeholder or shorter than 16 chars on non-loopback bind",
            });
        }
    }
    issues
}
