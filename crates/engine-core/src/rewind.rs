//! Lag-compensation transform history (`ringbuffer` power-of-2 + `glam` SIMD + `FxHashMap`).

use glam::{Quat, Vec3};
use ringbuffer::{AllocRingBuffer, RingBuffer};
use rustc_hash::FxHashMap;

use crate::components::EntityId;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformSnapshot {
    pub tick: u64,
    pub pos: Vec3,
    pub rot: Quat,
}

impl TransformSnapshot {
    pub fn new(tick: u64, pos: Vec3, rot: Quat) -> Self {
        Self { tick, pos, rot }
    }

    /// SIMD-accelerated linear position & spherical rotation interpolation.
    #[inline]
    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            tick: self.tick,
            pos: self.pos.lerp(other.pos, t),
            rot: self.rot.slerp(other.rot, t),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EntityHistory {
    frames: AllocRingBuffer<TransformSnapshot>,
}

impl EntityHistory {
    pub fn new(max_ticks: usize) -> Self {
        let cap = max_ticks.max(2).next_power_of_two();
        Self {
            frames: AllocRingBuffer::new(cap),
        }
    }

    #[inline]
    pub fn push(&mut self, snap: TransformSnapshot) {
        self.frames.push(snap);
    }

    /// Sample exact or interpolated transform at fractional tick `target_tick`.
    pub fn sample(&self, target_tick: f32) -> Option<TransformSnapshot> {
        let len = self.frames.len();
        let first = self.frames.front()?;
        let last = self.frames.back()?;

        if target_tick <= first.tick as f32 {
            return Some(*first);
        }
        if target_tick >= last.tick as f32 {
            return Some(*last);
        }

        let mut lo = 0usize;
        let mut hi = len;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if (self.frames[mid].tick as f32) <= target_tick {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }

        if lo == 0 {
            return Some(*first);
        }
        if lo >= len {
            return Some(*last);
        }

        let a = &self.frames[lo - 1];
        let b = &self.frames[lo];
        let span = (b.tick.saturating_sub(a.tick)).max(1) as f32;
        let t = (target_tick - a.tick as f32) / span;
        Some(a.lerp(b, t))
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

/// Fast `FxHashMap`-backed rewind registry for all tracked entities in a room.
pub struct RewindManager {
    histories: FxHashMap<EntityId, EntityHistory>,
    max_ticks: usize,
}

impl RewindManager {
    pub fn new(history_ticks: usize) -> Self {
        Self {
            histories: FxHashMap::default(),
            max_ticks: history_ticks.max(2),
        }
    }

    pub fn record(&mut self, entity: EntityId, snap: TransformSnapshot) {
        self.histories
            .entry(entity)
            .or_insert_with(|| EntityHistory::new(self.max_ticks))
            .push(snap);
    }

    pub fn sample(&self, entity: EntityId, target_tick: f32) -> Option<TransformSnapshot> {
        self.histories.get(&entity)?.sample(target_tick)
    }

    pub fn remove(&mut self, entity: EntityId) {
        self.histories.remove(&entity);
    }

    pub fn clear(&mut self) {
        self.histories.clear();
    }
}
