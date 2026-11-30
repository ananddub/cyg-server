//! Lock-free GCRA per-session rate limiter powered by `governor`.

use std::num::NonZeroU32;

use governor::clock::DefaultClock;
use governor::state::keyed::DefaultKeyedStateStore;
use governor::{Quota, RateLimiter};
use rustc_hash::FxHashMap;

use crate::SessionId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateDecision {
    Allow,
    Drop,
    Disconnect,
}

/// Per-session message rate limiter with automatic flood-disconnect threshold.
pub struct MessageRateLimits {
    limiter: RateLimiter<SessionId, DefaultKeyedStateStore<SessionId>, DefaultClock>,
    strikes: FxHashMap<SessionId, u32>,
    disconnect_after_strikes: u32,
}

impl MessageRateLimits {
    pub fn new(max_messages_per_second: u32, disconnect_after_strikes: u32) -> Self {
        let per_sec = NonZeroU32::new(max_messages_per_second.max(1)).expect("clamped >= 1");
        let quota = Quota::per_second(per_sec);
        Self {
            limiter: RateLimiter::dashmap(quota),
            strikes: FxHashMap::default(),
            disconnect_after_strikes: disconnect_after_strikes.max(1),
        }
    }

    #[inline]
    pub fn check(&mut self, session_id: &SessionId) -> RateDecision {
        match self.limiter.check_key(session_id) {
            Ok(()) => {
                if !self.strikes.is_empty() {
                    self.strikes.remove(session_id);
                }
                RateDecision::Allow
            }
            Err(_) => {
                let count = self.strikes.entry(session_id.clone()).or_insert(0);
                *count = count.saturating_add(1);
                if *count >= self.disconnect_after_strikes {
                    RateDecision::Disconnect
                } else {
                    RateDecision::Drop
                }
            }
        }
    }

    pub fn remove(&mut self, session_id: &SessionId) {
        self.strikes.remove(session_id);
    }

    pub fn retain_recent(&mut self) {
        self.limiter.retain_recent();
    }
}
