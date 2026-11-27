//! Optimistic predicted-event store (`PredictedEventChannel` / `confirmOn`).
//!
//! Uses `bitflags` for compact entry state, `FxHashMap` + `VecDeque` for O(1)
//! deduplication and eviction, and wraparound-safe ack sequence settlement.

use std::collections::VecDeque;

use bitflags::bitflags;
use rustc_hash::FxHashMap;

use crate::spawns::rtt_ttl_ms;

/// Default server command ticks past birth before an unconfirmed sim-born event rejects.
pub const DEFAULT_GRACE_TICKS: u32 = 10;
/// Maximum pending predicted events retained at once.
pub const MAX_PREDICTED_EVENTS: usize = 256;
/// Minimum wall-clock TTL for UI-born predicted events in milliseconds.
pub const MIN_EVENT_TTL_MS: f64 = 250.0;

bitflags! {
    /// Compact 1-byte bitflags for predicted event state.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PredictedEventFlags: u8 {
        const SIM_BORN = 1 << 0;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PredictedEventEntry {
    pub channel_id: u32,
    pub key: u64,
    pub flags: PredictedEventFlags,
    pub birth_seq: u32,
    pub grace_ticks: u32,
    pub predicted_at_ms: f64,
    pub ttl_ms: f64,
}

#[derive(Debug, Default)]
pub struct PredictedEventStore {
    order: VecDeque<(u32, u64)>,
    entries: FxHashMap<(u32, u64), PredictedEventEntry>,
}

impl PredictedEventStore {
    pub fn new() -> Self {
        Self {
            order: VecDeque::new(),
            entries: FxHashMap::default(),
        }
    }

    /// Record an optimistic predicted event. Returns `true` if newly inserted
    /// (caller should fire `onPredict`), or `false` if `(channel_id, key)` is
    /// already pending (replay-safe deduplication).
    pub fn predict(
        &mut self,
        channel_id: u32,
        key: u64,
        birth_seq: Option<u32>,
        grace_ticks: u32,
        now_ms: f64,
        rtt_ms: Option<f64>,
    ) -> bool {
        let id = (channel_id, key);
        if self.entries.contains_key(&id) {
            return false;
        }
        while self.entries.len() >= MAX_PREDICTED_EVENTS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        let ttl_ms = rtt_ttl_ms(rtt_ms, MIN_EVENT_TTL_MS);
        let flags = if birth_seq.is_some() {
            PredictedEventFlags::SIM_BORN
        } else {
            PredictedEventFlags::empty()
        };
        self.order.push_back(id);
        self.entries.insert(
            id,
            PredictedEventEntry {
                channel_id,
                key,
                flags,
                birth_seq: birth_seq.unwrap_or(0),
                grace_ticks: grace_ticks.max(1),
                predicted_at_ms: now_ms,
                ttl_ms,
            },
        );
        true
    }

    /// Confirm a pending event by `(channel_id, key)`. Returns `true` if found.
    pub fn confirm(&mut self, channel_id: u32, key: u64) -> bool {
        self.entries.remove(&(channel_id, key)).is_some()
    }

    /// Confirm the oldest pending event in `channel_id` (convenience for singleton channels).
    pub fn confirm_oldest(&mut self, channel_id: u32) -> Option<u64> {
        let id = self
            .order
            .iter()
            .copied()
            .find(|&(ch, key)| ch == channel_id && self.entries.contains_key(&(ch, key)))?;
        self.entries.remove(&id);
        Some(id.1)
    }

    /// Explicitly reject a pending event by `(channel_id, key)`. Returns `true` if found.
    pub fn reject(&mut self, channel_id: u32, key: u64) -> bool {
        self.confirm(channel_id, key)
    }

    /// Settle sim-born events whose `birth_seq + grace_ticks` has been passed by `ack_seq`.
    pub fn on_ack(&mut self, ack_seq: u32, rejected_out: &mut Vec<(u32, u64)>) {
        let entries = &mut self.entries;
        self.order.retain(|&id| {
            let Some(entry) = entries.get(&id) else {
                return false;
            };
            if entry.flags.contains(PredictedEventFlags::SIM_BORN) {
                let delta = ack_seq.wrapping_sub(entry.birth_seq);
                if delta >= entry.grace_ticks && delta < u32::MAX / 2 {
                    entries.remove(&id);
                    rejected_out.push(id);
                    return false;
                }
            }
            true
        });
    }

    /// Settle UI-born events (`!SIM_BORN`) whose wall-clock TTL has expired.
    pub fn tick(&mut self, now_ms: f64, rejected_out: &mut Vec<(u32, u64)>) {
        let entries = &mut self.entries;
        self.order.retain(|&id| {
            let Some(entry) = entries.get(&id) else {
                return false;
            };
            if !entry.flags.contains(PredictedEventFlags::SIM_BORN)
                && (now_ms - entry.predicted_at_ms) >= entry.ttl_ms
            {
                entries.remove(&id);
                rejected_out.push(id);
                return false;
            }
            true
        });
    }

    pub fn has(&self, channel_id: u32, key: u64) -> bool {
        self.entries.contains_key(&(channel_id, key))
    }

    pub fn has_channel(&self, channel_id: u32) -> bool {
        self.entries.keys().any(|&(ch, _)| ch == channel_id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }
}
