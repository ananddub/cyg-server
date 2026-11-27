//! Bandwidth Budgeting and Priority Accumulator state synchronization.
//!
//! Direct implementation of Glenn Fiedler's (Gaffer on Games) priority accumulation
//! and bandwidth budgeting algorithm from "State Synchronization" (2015).
//!
//! ### The Starvation Problem
//! If a game server simply selects entities by immediate priority (e.g. distance or interaction)
//! on every frame, high-priority objects (like interacting objects or close players) monopolize
//! the entire MTU packet. Distant or at-rest objects are never replicated to the client.
//!
//! ### The Priority Accumulator Solution
//! 1. Each observer/client maintains an accumulator float per entity across frames.
//! 2. Each tick, current priority is added: `acc[e] += current_priority(e)`.
//! 3. Entities are sorted by accumulated priority descending.
//! 4. Entities are walked in sorted order: if an entity's wire representation fits within the
//!    remaining packet byte budget, it is included and its accumulator is **reset to 0.0**.
//! 5. If it does not fit, it is skipped and its accumulator is **preserved**.
//! 6. Skipped entities continue accumulating priority over successive ticks, naturally bubbling
//!    to the front of the queue and guaranteeing zero starvation regardless of network limits.

use bitcode::Buffer;
use rustc_hash::FxHashMap;

use crate::packet::{BaselineDeltaBatch, DynamicDeltaBatch, EntityPatch};

pub use engine_constants::net::{
    BATCH_PREAMBLE_BYTES as DEFAULT_BATCH_PREAMBLE_BYTES,
    DEFAULT_MAX_ENTITIES_PER_PACKET, DEFAULT_MAX_PACKET_BYTES,
    IP_UDP_HEADER_OVERHEAD_BYTES as DEFAULT_PACKET_HEADER_OVERHEAD,
    SAFETY_MARGIN_BYTES as DEFAULT_SAFETY_MARGIN_BYTES,
};
pub use engine_constants::schema::OWNER_ENTITY_PRIORITY;

/// Per-client priority accumulator tracking accumulated weight across frames.
#[derive(Debug, Clone, Default)]
pub struct PriorityAccumulator {
    accumulators: FxHashMap<u32, f32>,
}

impl PriorityAccumulator {
    /// Create a new, empty priority accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a priority accumulator pre-allocated for `capacity` entities.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            accumulators: FxHashMap::with_capacity_and_hasher(capacity, Default::default()),
        }
    }

    /// Add an immediate priority delta to `entity_id`'s accumulated value.
    #[inline]
    pub fn accumulate(&mut self, entity_id: u32, priority: f32) {
        if priority.is_finite() && priority > 0.0 {
            *self.accumulators.entry(entity_id).or_insert(0.0) += priority;
        }
    }

    /// Accumulate priority based on Euclidean distance:
    ///
    /// `priority = base_weight * (1.0 / max(1.0, distance))`
    #[inline]
    pub fn accumulate_distance(&mut self, entity_id: u32, distance: f32, base_weight: f32) {
        if distance.is_finite() && base_weight.is_finite() && base_weight > 0.0 {
            let eff_dist = distance.max(1.0);
            let prio = base_weight / eff_dist;
            self.accumulate(entity_id, prio);
        }
    }

    /// Accumulate priority based on squared distance (avoiding `sqrt` if already computed):
    ///
    /// `priority = base_weight * (1.0 / max(1.0, sqrt(distance_sq)))`
    #[inline]
    pub fn accumulate_distance_sq(&mut self, entity_id: u32, distance_sq: f32, base_weight: f32) {
        if distance_sq.is_finite() && distance_sq >= 0.0 {
            self.accumulate_distance(entity_id, distance_sq.sqrt(), base_weight);
        }
    }

    /// Accumulate priority based on entity interaction state (Gaffer's Katamari model):
    /// interacting objects receive a high boost, while objects at rest receive a nominal weight.
    #[inline]
    pub fn accumulate_interaction(
        &mut self,
        entity_id: u32,
        is_interacting: bool,
        interacting_weight: f32,
        rest_weight: f32,
    ) {
        let weight = if is_interacting {
            interacting_weight
        } else {
            rest_weight
        };
        self.accumulate(entity_id, weight);
    }

    /// Retrieve the current accumulated priority for `entity_id` (defaults to 0.0).
    #[inline]
    pub fn get_priority(&self, entity_id: u32) -> f32 {
        self.accumulators.get(&entity_id).copied().unwrap_or(0.0)
    }

    /// Explicitly set the accumulated priority for `entity_id`.
    #[inline]
    pub fn set_priority(&mut self, entity_id: u32, priority: f32) {
        if priority.is_finite() {
            self.accumulators.insert(entity_id, priority.max(0.0));
        }
    }

    /// Reset `entity_id`'s accumulated priority to 0.0 (called when included in a sent packet).
    #[inline]
    pub fn reset(&mut self, entity_id: u32) {
        if let Some(val) = self.accumulators.get_mut(&entity_id) {
            *val = 0.0;
        }
    }

    /// Remove an entity from tracking (e.g. when despawned or permanently leaving AOI).
    #[inline]
    pub fn remove(&mut self, entity_id: u32) -> Option<f32> {
        self.accumulators.remove(&entity_id)
    }

    /// Retain only entities satisfying `predicate`.
    #[inline]
    pub fn retain<F>(&mut self, predicate: F)
    where
        F: FnMut(&u32, &mut f32) -> bool,
    {
        self.accumulators.retain(predicate);
    }

    /// Total number of tracked entities.
    #[inline]
    pub fn len(&self) -> usize {
        self.accumulators.len()
    }

    /// Whether any entities are currently tracked.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.accumulators.is_empty()
    }

    /// Clear all accumulated priorities.
    #[inline]
    pub fn clear(&mut self) {
        self.accumulators.clear();
    }
}

/// Configuration settings for the [`BandwidthBudgeter`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandwidthBudgetConfig {
    /// Maximum allowable UDP packet size in bytes (MTU upper bound).
    pub max_packet_bytes: usize,
    /// Estimated lower-layer protocol header size in bytes (e.g. 28 for IPv4 + UDP).
    pub packet_header_overhead_bytes: usize,
    /// Estimated batch preamble size in bytes (tick, ack, vector count prefixes).
    pub batch_preamble_bytes: usize,
    /// Conservative safety margin in bytes to guarantee packets never exceed MTU.
    pub safety_margin_bytes: usize,
    /// Hard cap on the number of entities included in a single packet.
    pub max_entities_per_packet: usize,
}

impl Default for BandwidthBudgetConfig {
    fn default() -> Self {
        Self {
            max_packet_bytes: DEFAULT_MAX_PACKET_BYTES,
            packet_header_overhead_bytes: DEFAULT_PACKET_HEADER_OVERHEAD,
            batch_preamble_bytes: DEFAULT_BATCH_PREAMBLE_BYTES,
            safety_margin_bytes: DEFAULT_SAFETY_MARGIN_BYTES,
            max_entities_per_packet: DEFAULT_MAX_ENTITIES_PER_PACKET,
        }
    }
}

impl BandwidthBudgetConfig {
    /// Configure budget for high-speed local area network (LAN) connections.
    pub fn lan() -> Self {
        Self {
            max_packet_bytes: 1400,
            packet_header_overhead_bytes: 28,
            batch_preamble_bytes: 16,
            safety_margin_bytes: 16,
            max_entities_per_packet: 256,
        }
    }

    /// Configure budget computed from a target bandwidth rate (in kbps) and tick rate.
    ///
    /// `bytes_per_tick = (kbps * 1000) / (8 * tick_rate)`
    pub fn from_target_rate(kbps: u32, tick_rate: u32, max_packet_bytes: usize) -> Self {
        let tick_rate = tick_rate.max(1);
        let bytes_per_sec = (kbps as u64 * 1000) / 8;
        let bytes_per_tick = (bytes_per_sec / tick_rate as u64) as usize;
        let effective_max = bytes_per_tick.clamp(128, max_packet_bytes);
        Self {
            max_packet_bytes: effective_max,
            ..Default::default()
        }
    }
}

/// Bandwidth budgeter that applies priority accumulation to prune state updates into MTU bounds.
pub struct BandwidthBudgeter {
    config: BandwidthBudgetConfig,
    base_budget_bytes: usize,
    current_budget_bytes: usize,
    congestion_scale: f32,
    encoder_buf: Buffer,
    sort_scratch: Vec<(usize, u32, f32)>,
}

impl Default for BandwidthBudgeter {
    fn default() -> Self {
        Self::new(BandwidthBudgetConfig::default())
    }
}

impl BandwidthBudgeter {
    /// Construct a new bandwidth budgeter with the specified configuration.
    pub fn new(config: BandwidthBudgetConfig) -> Self {
        let base = config.max_packet_bytes;
        Self {
            config,
            base_budget_bytes: base,
            current_budget_bytes: base,
            congestion_scale: 1.0,
            encoder_buf: Buffer::new(),
            sort_scratch: Vec::with_capacity(config.max_entities_per_packet),
        }
    }

    /// Construct a budgeter with a specific MTU packet byte limit.
    pub fn with_mtu(max_packet_bytes: usize) -> Self {
        let config = BandwidthBudgetConfig {
            max_packet_bytes,
            ..Default::default()
        };
        Self::new(config)
    }

    /// Construct a budgeter from target bandwidth rate and server tick rate.
    pub fn from_target_rate(kbps: u32, tick_rate: u32, max_packet_bytes: usize) -> Self {
        let config = BandwidthBudgetConfig::from_target_rate(kbps, tick_rate, max_packet_bytes);
        Self::new(config)
    }

    /// Scale available budget dynamically in response to congestion control (e.g. AIMD).
    ///
    /// Accepts a multiplier between `0.1` and `1.0`.
    pub fn apply_congestion_scale(&mut self, scale: f32) {
        let clamped = scale.clamp(0.1, 1.0);
        self.congestion_scale = clamped;
        let scaled = (self.base_budget_bytes as f32 * clamped).round() as usize;
        self.current_budget_bytes = scaled.max(
            self.config.packet_header_overhead_bytes
                + self.config.batch_preamble_bytes
                + self.config.safety_margin_bytes
                + 32,
        );
    }

    /// Reset congestion scale back to nominal (1.0).
    pub fn reset_congestion(&mut self) {
        self.apply_congestion_scale(1.0);
    }

    /// Current effective packet byte budget.
    #[inline]
    pub fn current_budget_bytes(&self) -> usize {
        self.current_budget_bytes
    }

    /// Effective payload byte budget available strictly for entity patches.
    #[inline]
    pub fn available_payload_budget(&self) -> usize {
        let overhead = self.config.packet_header_overhead_bytes
            + self.config.batch_preamble_bytes
            + self.config.safety_margin_bytes;
        self.current_budget_bytes.saturating_sub(overhead)
    }

    /// Filter a [`DynamicDeltaBatch`] using priority accumulation into a reusable output batch.
    ///
    /// Entities are sorted by accumulated priority descending. Entities that fit within the
    /// remaining payload budget are pushed to `out.updated`, and their priority in `accumulator`
    /// is reset to 0.0. Entities that do not fit are skipped, and their priority is preserved
    /// so they can be prioritized on subsequent frames.
    pub fn budget_delta_batch_into(
        &mut self,
        batch: &DynamicDeltaBatch,
        accumulator: &mut PriorityAccumulator,
        owner_entity: Option<u32>,
        out: &mut DynamicDeltaBatch,
    ) {
        out.tick = batch.tick;
        out.ack_seq = batch.ack_seq;
        out.removed.clear();
        out.removed.extend_from_slice(&batch.removed);
        out.updated.clear();

        if batch.updated.is_empty() {
            return;
        }

        // Measure wire size of the removed entities list
        let removed_bytes = if !batch.removed.is_empty() {
            self.encoder_buf.encode(&batch.removed).len()
        } else {
            0
        };

        let mut remaining_payload_budget = self
            .available_payload_budget()
            .saturating_sub(removed_bytes);

        // Populate sort scratch: (source_index, entity_id, priority)
        self.sort_scratch.clear();
        if self.sort_scratch.capacity() < batch.updated.len() {
            self.sort_scratch.reserve(batch.updated.len());
        }

        for (idx, ent) in batch.updated.iter().enumerate() {
            let priority = if owner_entity == Some(ent.entity_id) {
                OWNER_ENTITY_PRIORITY
            } else {
                accumulator.get_priority(ent.entity_id)
            };
            self.sort_scratch.push((idx, ent.entity_id, priority));
        }

        // Sort descending by priority (highest priority first)
        self.sort_scratch.sort_unstable_by(|a, b| {
            b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut included_count = 0;
        let max_entities = self.config.max_entities_per_packet;

        // Walk entities in priority order and pack into budget
        for &(source_idx, entity_id, _prio) in &self.sort_scratch {
            if included_count >= max_entities {
                break;
            }

            let ent = &batch.updated[source_idx];
            let ent_wire_size = self.encoder_buf.encode(ent).len();

            if ent_wire_size <= remaining_payload_budget {
                out.updated.push(ent.clone());
                remaining_payload_budget -= ent_wire_size;
                included_count += 1;
                // Reset priority on successful delivery/inclusion
                accumulator.reset(entity_id);
            }
            // If it does not fit: skip it!
            // Priority is NOT reset, ensuring it is preserved and promoted next tick.
        }
    }

    /// Filter a [`DynamicDeltaBatch`] using priority accumulation, returning a new batch.
    pub fn budget_delta_batch(
        &mut self,
        batch: &DynamicDeltaBatch,
        accumulator: &mut PriorityAccumulator,
        owner_entity: Option<u32>,
    ) -> DynamicDeltaBatch {
        let mut out = DynamicDeltaBatch {
            tick: batch.tick,
            ack_seq: batch.ack_seq,
            updated: Vec::with_capacity(batch.updated.len().min(self.config.max_entities_per_packet)),
            removed: Vec::with_capacity(batch.removed.len()),
        };
        self.budget_delta_batch_into(batch, accumulator, owner_entity, &mut out);
        out
    }

    /// Filter a [`BaselineDeltaBatch`] using priority accumulation into a reusable output batch.
    pub fn budget_baseline_delta_batch_into(
        &mut self,
        batch: &BaselineDeltaBatch,
        accumulator: &mut PriorityAccumulator,
        owner_entity: Option<u32>,
        out: &mut BaselineDeltaBatch,
    ) {
        out.base_tick = batch.base_tick;
        out.target_tick = batch.target_tick;
        out.ack_seq = batch.ack_seq;
        out.despawned.clear();
        out.despawned.extend_from_slice(&batch.despawned);
        out.spawned.clear();
        out.updated.clear();

        let despawned_bytes = if !batch.despawned.is_empty() {
            self.encoder_buf.encode(&batch.despawned).len()
        } else {
            0
        };

        let mut remaining_payload_budget = self
            .available_payload_budget()
            .saturating_sub(despawned_bytes);

        // First prioritize spawns (critical: new entities entering view)
        let max_entities = self.config.max_entities_per_packet;
        let mut included_count = 0;

        for spawn in &batch.spawned {
            if included_count >= max_entities {
                break;
            }
            let spawn_size = self.encoder_buf.encode(spawn).len();
            if spawn_size <= remaining_payload_budget {
                out.spawned.push(spawn.clone());
                remaining_payload_budget -= spawn_size;
                included_count += 1;
                accumulator.reset(spawn.entity_id);
            }
        }

        // Now prioritize updates among remaining budget
        self.sort_scratch.clear();
        if self.sort_scratch.capacity() < batch.updated.len() {
            self.sort_scratch.reserve(batch.updated.len());
        }

        for (idx, ent) in batch.updated.iter().enumerate() {
            let priority = if owner_entity == Some(ent.entity_id) {
                OWNER_ENTITY_PRIORITY
            } else {
                accumulator.get_priority(ent.entity_id)
            };
            self.sort_scratch.push((idx, ent.entity_id, priority));
        }

        self.sort_scratch.sort_unstable_by(|a, b| {
            b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)
        });

        for &(source_idx, entity_id, _prio) in &self.sort_scratch {
            if included_count >= max_entities {
                break;
            }

            let ent = &batch.updated[source_idx];
            let ent_wire_size = self.encoder_buf.encode(ent).len();

            if ent_wire_size <= remaining_payload_budget {
                out.updated.push(ent.clone());
                remaining_payload_budget -= ent_wire_size;
                included_count += 1;
                accumulator.reset(entity_id);
            }
        }
    }

    /// Filter a [`BaselineDeltaBatch`] using priority accumulation, returning a new batch.
    pub fn budget_baseline_delta_batch(
        &mut self,
        batch: &BaselineDeltaBatch,
        accumulator: &mut PriorityAccumulator,
        owner_entity: Option<u32>,
    ) -> BaselineDeltaBatch {
        let mut out = BaselineDeltaBatch {
            base_tick: batch.base_tick,
            target_tick: batch.target_tick,
            ack_seq: batch.ack_seq,
            updated: Vec::with_capacity(batch.updated.len().min(self.config.max_entities_per_packet)),
            spawned: Vec::with_capacity(batch.spawned.len()),
            despawned: Vec::with_capacity(batch.despawned.len()),
        };
        self.budget_baseline_delta_batch_into(batch, accumulator, owner_entity, &mut out);
        out
    }

    /// Filter a slice of entity patches into an output vector adhering to the remaining payload budget.
    pub fn budget_patches_into(
        &mut self,
        patches: &[EntityPatch],
        accumulator: &mut PriorityAccumulator,
        owner_entity: Option<u32>,
        out: &mut Vec<EntityPatch>,
    ) -> usize {
        out.clear();
        if patches.is_empty() {
            return 0;
        }

        let mut remaining = self.available_payload_budget();
        self.sort_scratch.clear();
        if self.sort_scratch.capacity() < patches.len() {
            self.sort_scratch.reserve(patches.len());
        }

        for (idx, ent) in patches.iter().enumerate() {
            let priority = if owner_entity == Some(ent.entity_id) {
                OWNER_ENTITY_PRIORITY
            } else {
                accumulator.get_priority(ent.entity_id)
            };
            self.sort_scratch.push((idx, ent.entity_id, priority));
        }

        self.sort_scratch.sort_unstable_by(|a, b| {
            b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut used_bytes = 0;
        let mut included = 0;
        let max_entities = self.config.max_entities_per_packet;

        for &(idx, entity_id, _prio) in &self.sort_scratch {
            if included >= max_entities {
                break;
            }
            let ent = &patches[idx];
            let ent_size = self.encoder_buf.encode(ent).len();
            if ent_size <= remaining {
                out.push(ent.clone());
                remaining -= ent_size;
                used_bytes += ent_size;
                included += 1;
                accumulator.reset(entity_id);
            }
        }
        used_bytes
    }
}
