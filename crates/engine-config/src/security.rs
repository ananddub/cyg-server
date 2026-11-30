//! Boot-time secret strength auditing.

use std::net::{IpAddr, SocketAddr};

use crate::game::{DEV_SEAT_SECRET, GameConfig};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretIssue {
    pub field: &'static str,
    pub reason: &'static str,
}

/// True for `localhost` or a loopback IP, with or without a port (`127.0.0.1:80`, `[::1]:80`).
/// Anything unparsable is treated as public (fail closed).
const MIN_SECRET_LEN: usize = 16;
const WEAK_REASON: &str = "placeholder or shorter than 16 chars on non-loopback bind";

fn is_loopback_bind(addr: &str) -> bool {
    let a = addr.trim();
    if a.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(sock) = a.parse::<SocketAddr>() {
        return sock.ip().to_canonical().is_loopback();
    }
    let ip = a.trim_start_matches('[').trim_end_matches(']');
    ip.parse::<IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn is_loopback_ws_url(url: &str) -> bool {
    let Some(rest) = url.trim().strip_prefix("ws://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Reject userinfo tricks like `ws://127.0.0.1@evil.example/`.
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(h) => h.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    is_loopback_bind(host)
}

fn is_weak_or_placeholder(secret: &str) -> bool {
    let s = secret.trim();
    s.len() < MIN_SECRET_LEN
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
            reason: WEAK_REASON,
        });
    }

    if !cfg.webhook.url.is_empty() && is_weak_or_placeholder(&cfg.webhook.secret) {
        issues.push(SecretIssue {
            field: "webhook.secret",
            reason: WEAK_REASON,
        });
    }

    if cfg.backend_ws.enabled() && is_weak_or_placeholder(&cfg.backend_ws.secret) {
        issues.push(SecretIssue {
            field: "backend_ws.secret",
            reason: WEAK_REASON,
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
                reason: WEAK_REASON,
            });
        }
    }
    issues
}
