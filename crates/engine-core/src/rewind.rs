//! Lag-compensation transform history (`ringbuffer` power-of-2 + `glam` SIMD + `FxHashMap`).

use glam::{Quat, Vec3};
use ringbuffer::{AllocRingBuffer, RingBuffer};
use rustc_hash::FxHashMap;

use smallvec::SmallVec;

use crate::components::EntityId;
use crate::hitbox::{Hitbox, ray_sphere};

/// Entities whose history or hitboxes are kept, per room.
pub const MAX_REWIND_ENTITIES: usize = 8_192;
/// Hitboxes of one entity.
pub const MAX_HITBOXES: usize = 16;
/// A room may record less often than every tick; an entity unrecorded for longer
/// than this many ticks was gone.
const STALE_TICKS: f32 = 2.5;

/// What a ray struck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    pub entity: EntityId,
    pub part: i32,
    pub distance: f32,
    pub point: Vec3,
}

#[derive(Debug, Clone, Default)]
struct Hitboxes {
    boxes: SmallVec<[Hitbox; 4]>,
    /// Radius around the entity that holds them all.
    reach: f32,
}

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
        // A second record of one tick replaces the first.
        match self.frames.back_mut() {
            Some(last) if last.tick == snap.tick => *last = snap,
            _ => {
                self.frames.push(snap);
            }
        }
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

    /// Where the entity was at `tick`, or `None` if it was not there: not yet
    /// recorded, or no longer. Beyond a full history the oldest record stands.
    pub fn present_at(&self, tick: f32) -> Option<TransformSnapshot> {
        let first = self.frames.front()?;
        let last = self.frames.back()?;
        let too_early = tick < first.tick as f32 - STALE_TICKS && !self.frames.is_full();
        if too_early || tick > last.tick as f32 + STALE_TICKS {
            return None;
        }
        self.sample(tick)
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
    hitboxes: FxHashMap<EntityId, Hitboxes>,
    max_ticks: usize,
}

impl RewindManager {
    pub fn new(history_ticks: usize) -> Self {
        Self {
            histories: FxHashMap::default(),
            hitboxes: FxHashMap::default(),
            max_ticks: history_ticks.max(2),
        }
    }

    pub fn record(&mut self, entity: EntityId, snap: TransformSnapshot) {
        if !snap.pos.is_finite() || !snap.rot.is_finite() {
            return;
        }
        if self.histories.len() >= MAX_REWIND_ENTITIES && !self.histories.contains_key(&entity) {
            return;
        }
        self.histories
            .entry(entity)
            .or_insert_with(|| EntityHistory::new(self.max_ticks))
            .push(snap);
    }

    pub fn sample(&self, entity: EntityId, target_tick: f32) -> Option<TransformSnapshot> {
        self.histories.get(&entity)?.sample(target_tick)
    }

    /// Give an entity another shape that rays can hit. Shapes beyond
    /// [`MAX_HITBOXES`] and nonsense ones are ignored.
    pub fn add_hitbox(&mut self, entity: EntityId, hitbox: Hitbox) {
        if !hitbox.shape.is_valid()
            || (self.hitboxes.len() >= MAX_REWIND_ENTITIES && !self.hitboxes.contains_key(&entity))
        {
            return;
        }
        let held = self.hitboxes.entry(entity).or_default();
        if held.boxes.len() < MAX_HITBOXES {
            held.boxes.push(hitbox);
            held.reach = held.reach.max(hitbox.shape.reach());
        }
    }

    pub fn clear_hitboxes(&mut self, entity: EntityId) {
        self.hitboxes.remove(&entity);
    }

    /// The nearest hitbox a ray meets within `max_distance`, with every entity
    /// where it was at `tick`. `ignore` is usually the shooter.
    pub fn raycast(
        &self,
        tick: f32,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        ignore: Option<EntityId>,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        if !origin.is_finite() || max_distance.is_nan() {
            return None;
        }
        let mut best: Option<RayHit> = None;
        for (&entity, held) in &self.hitboxes {
            if Some(entity) == ignore {
                continue;
            }
            let Some(at) = self
                .histories
                .get(&entity)
                .and_then(|history| history.present_at(tick))
            else {
                continue;
            };
            let limit = best.map_or(max_distance, |hit| hit.distance);
            // Skip entities the ray cannot reach.
            match ray_sphere(origin - at.pos, direction, held.reach) {
                Some(distance) if distance <= limit => {}
                _ => continue,
            }
            let turn = at.rot.normalize().inverse();
            let local_origin = turn * (origin - at.pos);
            let local_direction = turn * direction;
            for hitbox in &held.boxes {
                let Some(distance) = hitbox.shape.ray(local_origin, local_direction) else {
                    continue;
                };
                let nearer = best.is_none_or(|hit| {
                    // Ties go to the lower entity and part, whatever the order.
                    (distance, entity.0, hitbox.part) < (hit.distance, hit.entity.0, hit.part)
                });
                if distance <= max_distance && nearer {
                    best = Some(RayHit {
                        entity,
                        part: hitbox.part,
                        distance,
                        point: origin + direction * distance,
                    });
                }
            }
        }
        best
    }

    pub fn remove(&mut self, entity: EntityId) {
        self.histories.remove(&entity);
        self.hitboxes.remove(&entity);
    }

    pub fn clear(&mut self) {
        self.histories.clear();
        self.hitboxes.clear();
    }
}
