//! The server's certificate, for `https://` and `wss://`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// With both files set, the HTTP API, signaling and game WebSockets use TLS and
/// no longer answer without it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TlsConfig {
    /// PEM certificate chain, the server's certificate first.
    pub cert_file: PathBuf,
    /// PEM private key of that certificate.
    pub key_file: PathBuf,
}

impl TlsConfig {
    pub fn is_off(&self) -> bool {
        self.cert_file.as_os_str().is_empty() && self.key_file.as_os_str().is_empty()
    }
}
