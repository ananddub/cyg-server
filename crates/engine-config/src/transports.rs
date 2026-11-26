//! Transport lane definitions for client-server connections.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;
use strum::{AsRefStr, Display, EnumIter, EnumString};

/// Network transport lanes the server can open.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    Display,
    AsRefStr,
    EnumIter,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
pub enum Lane {
    /// WebRTC DataChannel — browsers and ICE-capable clients.
    #[serde(alias = "webrtc", alias = "webrtc_datachannel")]
    #[strum(serialize = "webrtc", to_string = "webrtc")]
    WebRtc,
    /// WebSocket room-data lane — Godot / Unity / Unreal / browser fallback.
    #[serde(alias = "websocket", alias = "ws")]
    #[strum(serialize = "websocket", to_string = "websocket")]
    WebSocket,
    /// Raw UDP — native engine plugins and ultra-low latency clients.
    #[serde(alias = "native_udp")]
    Udp,
    /// QUIC / WebTransport — multiplexed stream/datagram transport.
    #[serde(alias = "webtransport")]
    Quic,
}

impl Lane {
    pub fn purpose(self) -> &'static str {
        match self {
            Lane::WebRtc => "browsers, low-latency DataChannel",
            Lane::WebSocket => "Godot / Unity / Unreal / JS clients",
            Lane::Udp => "native engine plugins",
            Lane::Quic => "QUIC / WebTransport clients",
        }
    }
}

/// Configured transport lanes and per-lane limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct TransportsConfig {
    /// Enabled network lanes.
    #[default(vec![Lane::WebRtc, Lane::WebSocket, Lane::Udp])]
    pub lanes: Vec<Lane>,
    /// Maximum UDP/DataChannel packet payload size in bytes.
    #[default = 1200]
    pub max_packet_bytes: usize,
}

impl TransportsConfig {
    pub fn is_enabled(&self, lane: Lane) -> bool {
        self.lanes.contains(&lane)
    }

    pub fn clamp(&mut self) {
        self.lanes.sort_unstable();
        self.lanes.dedup();
        self.max_packet_bytes = self.max_packet_bytes.clamp(256, 65_507);
    }
}
