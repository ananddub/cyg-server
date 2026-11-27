//! Room lifecycle, idle reaping, seat holds, and graceful shutdown settings.

use serde::{Deserialize, Serialize};
use smart_default::SmartDefault;
use std::time::Duration;

use engine_constants::config::MAX_WINDOW_SECONDS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SmartDefault)]
#[serde(default)]
pub struct LifecycleConfig {
    /// Hard maximum lifetime of a room in seconds (0 = unlimited).
    #[default = 0]
    pub room_max_seconds: u64,
    /// Seconds to wait before reaping an empty room.
    #[default = 30]
    pub reap_idle_secs: u64,
    /// Milliseconds without packets before a peer is considered idle/dropped.
    #[default = 3_000]
    pub peer_idle_ms: u64,
    /// Seconds to hold a matchmaker-reserved seat before expiring.
    #[default = 120]
    pub seat_hold_secs: u64,
    /// Room names that should never be reaped when empty.
    pub persistent_rooms: Vec<String>,
    /// Grace period in seconds for draining active rooms on shutdown.
    #[default = 15]
    pub drain_grace_secs: u64,
    /// How long shutdown waits for managed threads before detaching them.
    #[default = 5]
    pub thread_join_grace_secs: u64,
}

impl LifecycleConfig {
    pub fn clamp(&mut self) {
        self.room_max_seconds = self.room_max_seconds.min(MAX_WINDOW_SECONDS);
        self.reap_idle_secs = self.reap_idle_secs.clamp(1, MAX_WINDOW_SECONDS);
        self.peer_idle_ms = self.peer_idle_ms.clamp(250, 10 * 60 * 1000);
        self.seat_hold_secs = self.seat_hold_secs.clamp(1, MAX_WINDOW_SECONDS);
        self.persistent_rooms.retain(|name| !name.trim().is_empty());
        self.drain_grace_secs = self.drain_grace_secs.clamp(1, 300);
        self.thread_join_grace_secs = self.thread_join_grace_secs.clamp(1, 60);
    }

    pub fn peer_idle(&self) -> Duration {
        Duration::from_millis(self.peer_idle_ms)
    }

    pub fn reap_idle(&self) -> Duration {
        Duration::from_secs(self.reap_idle_secs)
    }
}
