//! Ring-buffer snapshot history and baseline delta compression (Quake 3 / Gaffer model).

use engine_constants::schema::DEFAULT_SNAPSHOT_HISTORY_CAPACITY;
use ringbuffer::{AllocRingBuffer, RingBuffer};
use rustc_hash::FxHashMap;

use crate::packet::{BaselineDeltaBatch, DirtyMask, EntityPatch, FieldPatch, PatchOp, WireValue};

/// Default capacity for snapshot history: 64 ticks (~1.06 seconds at 60 Hz).
pub const DEFAULT_HISTORY_CAPACITY: usize = DEFAULT_SNAPSHOT_HISTORY_CAPACITY;

/// Immutable snapshot of all world entities and their dirty masks for a single tick.
#[derive(Debug, Clone, PartialEq)]
pub struct TickSnapshot {
    pub tick: u64,
    pub entities: FxHashMap<u32, FxHashMap<u8, WireValue>>,
    pub dirty_masks: FxHashMap<u32, DirtyMask>,
}

/// Power-of-2 circular history buffer of recent room snapshots.
#[derive(Debug, Clone)]
pub struct SnapshotHistory {
    capacity: usize,
    snapshots: AllocRingBuffer<TickSnapshot>,
}

impl Default for SnapshotHistory {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_CAPACITY)
    }
}

impl SnapshotHistory {
    /// Create a new history buffer holding up to `capacity` snapshots.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(4),
            snapshots: AllocRingBuffer::new(capacity.max(4)),
        }
    }

    /// Record a completed tick's entity state and dirty masks into the history.
    pub fn record(
        &mut self,
        tick: u64,
        entities: FxHashMap<u32, FxHashMap<u8, WireValue>>,
        dirty_masks: FxHashMap<u32, DirtyMask>,
    ) {
        self.snapshots.push(TickSnapshot {
            tick,
            entities,
            dirty_masks,
        });
    }

    /// Check if a snapshot for `tick` is still available in the history buffer.
    pub fn has_tick(&self, tick: u64) -> bool {
        self.get(tick).is_some()
    }

    /// Retrieve the snapshot for `tick`, or `None` if it was already evicted or never recorded.
    pub fn get(&self, tick: u64) -> Option<&TickSnapshot> {
        self.snapshots.iter().find(|s| s.tick == tick)
    }

    /// Oldest tick currently available in the buffer.
    pub fn oldest_tick(&self) -> Option<u64> {
        self.snapshots.peek().map(|s| s.tick)
    }

    /// Newest (most recently recorded) tick in the buffer.
    pub fn newest_tick(&self) -> Option<u64> {
        self.snapshots.iter().last().map(|s| s.tick)
    }

    /// Total capacity of this history ring buffer.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of snapshots currently held in memory.
    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    /// Whether the history buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// Clear all stored snapshots.
    pub fn clear(&mut self) {
        self.snapshots.clear();
    }

    /// Compute delta of `target_tick` relative to `base_tick` into `out`.
    ///
    /// If `base_tick == 0` or is no longer available in the ring buffer, `out` is populated
    /// as a full baseline snapshot with `out.base_tick = 0` and this function returns `false`.
    ///
    /// If `base_tick` is available, only changed fields, newly spawned entities, and
    /// despawned entities are emitted, and this function returns `true`.
    pub fn diff_baseline_into(
        &self,
        base_tick: u64,
        target_tick: u64,
        ack_seq: u32,
        out: &mut BaselineDeltaBatch,
    ) -> bool {
        let Some(target) = self.get(target_tick) else {
            out.base_tick = 0;
            out.target_tick = target_tick;
            out.ack_seq = ack_seq;
            out.updated.clear();
            out.spawned.clear();
            out.despawned.clear();
            return false;
        };

        let base = if base_tick == 0 {
            None
        } else {
            self.get(base_tick)
        };

        out.target_tick = target_tick;
        out.ack_seq = ack_seq;
        out.updated.clear();
        out.spawned.clear();
        out.despawned.clear();

        match base {
            None => {
                // Fallback: Full baseline snapshot (client has no baseline or missed window)
                out.base_tick = 0;
                for (&entity_id, fields) in &target.entities {
                    let mut patches = Vec::with_capacity(fields.len());
                    for (&field_idx, val) in fields {
                        patches.push(FieldPatch {
                            field_idx,
                            op: PatchOp::Set(val.clone()),
                        });
                    }
                    out.spawned.push(EntityPatch { entity_id, patches });
                }
                out.spawned.sort_unstable_by_key(|e| e.entity_id);
                for ent in &mut out.spawned {
                    ent.patches.sort_unstable_by_key(|p| p.field_idx);
                }
                false
            }
            Some(base) => {
                out.base_tick = base_tick;

                // 1. Despawned: in base but no longer in target
                for &entity_id in base.entities.keys() {
                    if !target.entities.contains_key(&entity_id) {
                        out.despawned.push(entity_id);
                    }
                }
                out.despawned.sort_unstable();

                // 2. Spawned: in target but not in base
                for (&entity_id, target_fields) in &target.entities {
                    if !base.entities.contains_key(&entity_id) {
                        let mut patches = Vec::with_capacity(target_fields.len());
                        for (&field_idx, val) in target_fields {
                            patches.push(FieldPatch {
                                field_idx,
                                op: PatchOp::Set(val.clone()),
                            });
                        }
                        patches.sort_unstable_by_key(|p| p.field_idx);
                        out.spawned.push(EntityPatch { entity_id, patches });
                    }
                }
                out.spawned.sort_unstable_by_key(|e| e.entity_id);

                // 3. Updated: in both, check which fields changed
                for (&entity_id, target_fields) in &target.entities {
                    if let Some(base_fields) = base.entities.get(&entity_id) {
                        let mut patches = Vec::new();
                        for (&field_idx, target_val) in target_fields {
                            let changed = match base_fields.get(&field_idx) {
                                Some(base_val) => base_val != target_val,
                                None => true, // new field added to entity
                            };
                            if changed {
                                patches.push(FieldPatch {
                                    field_idx,
                                    op: PatchOp::Set(target_val.clone()),
                                });
                            }
                        }
                        if !patches.is_empty() {
                            patches.sort_unstable_by_key(|p| p.field_idx);
                            out.updated.push(EntityPatch { entity_id, patches });
                        }
                    }
                }
                out.updated.sort_unstable_by_key(|e| e.entity_id);

                true
            }
        }
    }
}

/// Apply a [`BaselineDeltaBatch`] onto client-side entity state (zero retransmission catch-up).
pub fn apply_baseline_delta(
    state: &mut FxHashMap<u32, FxHashMap<u8, WireValue>>,
    batch: &BaselineDeltaBatch,
) {
    if batch.is_full_snapshot() {
        state.clear();
    }

    // 1. Remove despawned entities
    for &id in &batch.despawned {
        state.remove(&id);
    }

    // 2. Add spawned entities
    for ent in &batch.spawned {
        let entry = state.entry(ent.entity_id).or_default();
        for patch in &ent.patches {
            if let PatchOp::Set(ref val) = patch.op {
                entry.insert(patch.field_idx, val.clone());
            }
        }
    }

    // 3. Apply field updates
    for ent in &batch.updated {
        let entry = state.entry(ent.entity_id).or_default();
        for patch in &ent.patches {
            if let PatchOp::Set(ref val) = patch.op {
                entry.insert(patch.field_idx, val.clone());
            }
        }
    }
}
