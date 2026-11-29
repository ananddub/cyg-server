//! Persistent two-way WebSocket to the operator's backend.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct BackendWsConfig {
    /// `ws://` or `wss://` endpoint the server dials. Empty disables the channel.
    pub url: String,
    /// HMAC key; same semantics as `webhook.secret` (may be equal to it).
    pub secret: String,
    /// Stable id of this game server, sent in the hello (multi-node backends).
    pub server_id: String,
    #[default = 250]
    pub reconnect_min_ms: u64,
    #[default = 15_000]
    pub reconnect_max_ms: u64,
    /// Ping every N ms; connection is dead if no frame (any) arrives within `heartbeat_timeout_ms`.
    #[default = 15_000]
    pub heartbeat_ms: u64,
    #[default = 45_000]
    pub heartbeat_timeout_ms: u64,
    #[default = 5_000]
    pub connect_timeout_ms: u64,
    /// Max accepted/sent text frame size.
    #[default = 262_144]
    pub max_frame_bytes: usize,
    /// Max unacked events buffered in outbox (server->backend).
    #[default = 8_192]
    pub outbox_cap: usize,
    /// Max total bytes of unacked events buffered in outbox (16 MiB).
    #[default = 16_777_216]
    pub outbox_max_bytes: usize,
    /// Drop unacked outbox events older than this (ms).
    #[default = 300_000]
    pub outbox_ttl_ms: u64,
    /// If front of outbox goes unacked for this long while connected, treat link as dead.
    #[default = 10_000]
    pub ack_timeout_ms: u64,
    /// Emit cumulative inbound ack every N processed events.
    #[default = 32]
    pub ack_every: usize,
    /// Emit cumulative inbound ack after at most this delay (ms).
    #[default = 20]
    pub ack_delay_ms: u64,
    /// Inbound dedupe window size.
    #[default = 4_096]
    pub replay_inbox_window: usize,
    /// Max backend events delivered into WASM per sim tick.
    #[default = 256]
    pub max_inbound_per_tick: usize,
}

impl BackendWsConfig {
    pub fn enabled(&self) -> bool {
        !self.url.is_empty()
    }

    pub fn clamp(&mut self) {
        self.reconnect_min_ms = self.reconnect_min_ms.clamp(50, 60_000);
        self.reconnect_max_ms = self.reconnect_max_ms.clamp(self.reconnect_min_ms, 300_000);
        self.heartbeat_ms = self.heartbeat_ms.clamp(1_000, 120_000);
        self.heartbeat_timeout_ms = self
            .heartbeat_timeout_ms
            .clamp(self.heartbeat_ms * 2, 600_000);
        self.connect_timeout_ms = self.connect_timeout_ms.clamp(500, 60_000);
        self.max_frame_bytes = self.max_frame_bytes.clamp(1024, 4 << 20);
        self.outbox_cap = self.outbox_cap.clamp(16, 65_536);
        self.outbox_max_bytes = self.outbox_max_bytes.clamp(64 * 1024, 256 << 20);
        self.outbox_ttl_ms = self.outbox_ttl_ms.clamp(1_000, 3_600_000);
        self.ack_timeout_ms = self.ack_timeout_ms.clamp(1_000, 120_000);
        self.ack_every = self.ack_every.clamp(1, 1024);
        self.ack_delay_ms = self.ack_delay_ms.clamp(1, 5_000);
        self.replay_inbox_window = self.replay_inbox_window.clamp(64, 65_536);
        self.max_inbound_per_tick = self.max_inbound_per_tick.clamp(1, 4096);
    }
}
