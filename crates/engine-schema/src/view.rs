//! Per-client `StateView` visibility filtering and zero-alloc enter/exit diffing.

use rustc_hash::FxHashSet;

use crate::descriptor::SchemaDescriptor;
use crate::flags::FieldFlags;
use crate::packet::{DynamicDeltaBatch, EntityPatch, FieldPatch};

/// Per-client visibility filter tracking which entities (e.g. Top-K spatial AOI)
/// and view tags a client is currently subscribed to.
#[derive(Debug, Clone, Default)]
pub struct StateView {
    visible: FxHashSet<u32>,
    scratch: FxHashSet<u32>,
    tags: u64,
}

impl StateView {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn add(&mut self, entity_id: u32) -> bool {
        self.visible.insert(entity_id)
    }

    #[inline]
    pub fn remove(&mut self, entity_id: u32) -> bool {
        self.visible.remove(&entity_id)
    }

    #[inline]
    pub fn has(&self, entity_id: u32) -> bool {
        self.visible.contains(&entity_id)
    }

    #[inline]
    pub fn set_tag(&mut self, tag: u8) {
        if tag < 64 {
            self.tags |= 1u64 << tag;
        }
    }

    #[inline]
    pub fn clear_tag(&mut self, tag: u8) {
        if tag < 64 {
            self.tags &= !(1u64 << tag);
        }
    }

    #[inline]
    pub fn has_tag(&self, tag: u8) -> bool {
        tag < 64 && (self.tags & (1u64 << tag)) != 0
    }

    pub fn visible_count(&self) -> usize {
        self.visible.len()
    }

    pub fn clear(&mut self) {
        self.visible.clear();
        self.scratch.clear();
    }

    /// Replace the visible set with `next_ids` (e.g. from `SpatialIndex::query_top_k_into`)
    /// using a reusable scratch set (zero heap allocations after warmup) and populate
    /// `entered_out` / `exited_out`.
    pub fn update_visible(
        &mut self,
        next_ids: &[u32],
        entered_out: &mut Vec<u32>,
        exited_out: &mut Vec<u32>,
    ) {
        entered_out.clear();
        exited_out.clear();
        self.scratch.clear();

        // Fast path 1: initial empty visible set
        if self.visible.is_empty() {
            if self.scratch.capacity() < next_ids.len() {
                self.scratch.reserve(next_ids.len());
            }
            for &id in next_ids {
                if self.scratch.insert(id) {
                    entered_out.push(id);
                }
            }
            std::mem::swap(&mut self.visible, &mut self.scratch);
            return;
        }

        // Fast path 2: empty next_ids (despawn all)
        if next_ids.is_empty() {
            exited_out.extend(self.visible.drain());
            exited_out.sort_unstable();
            return;
        }

        if self.scratch.capacity() < next_ids.len() {
            self.scratch.reserve(next_ids.len());
        }

        for &id in next_ids {
            if self.scratch.insert(id) && !self.visible.contains(&id) {
                entered_out.push(id);
            }
        }

        for &id in &self.visible {
            if !self.scratch.contains(&id) {
                exited_out.push(id);
            }
        }
        exited_out.sort_unstable();

        std::mem::swap(&mut self.visible, &mut self.scratch);
    }
}

/// Filter a [`DynamicDeltaBatch`] into a reusable `out` batch (zero-allocation after warmup).
pub fn filter_batch_for_view_into(
    batch: &DynamicDeltaBatch,
    desc: &SchemaDescriptor,
    view: &StateView,
    owner_entity: Option<u32>,
    out: &mut DynamicDeltaBatch,
) {
    out.tick = batch.tick;
    out.ack_seq = batch.ack_seq;
    out.removed.clear();
    out.removed.extend_from_slice(&batch.removed);

    let (private_mask, owner_only_mask, view_mask) = desc.flag_masks();
    let restricted_mask = private_mask | owner_only_mask | view_mask;

    // Check once per schema: does this schema have ANY field without restricted flags?
    // If not, any entity that is neither in_view nor owned can never have any field pass.
    let schema_has_unrestricted = if desc.fields.len() <= 64 {
        let field_count = desc.fields.len() as u32;
        let all_fields_mask = if field_count == 64 {
            u64::MAX
        } else {
            (1u64 << field_count) - 1
        };
        (all_fields_mask & !restricted_mask) != 0
    } else {
        desc.fields.iter().any(|f| {
            !f.field_flags()
                .intersects(FieldFlags::PRIVATE | FieldFlags::OWNER_ONLY | FieldFlags::VIEW)
        })
    };

    let old_len = out.updated.len();
    let mut out_idx = 0;

    let check_patch = |patch: &FieldPatch, is_owner: bool, in_view: bool| -> bool {
        if (patch.field_idx as usize) < 64 {
            let bit = 1u64 << patch.field_idx;
            if (private_mask & bit) != 0 {
                return false;
            }
            if (owner_only_mask & bit) != 0 && !is_owner {
                return false;
            }
            if (view_mask & bit) != 0 && !in_view {
                return false;
            }
            true
        } else {
            let flags = desc
                .fields
                .get(patch.field_idx as usize)
                .map(|f| f.field_flags())
                .unwrap_or(FieldFlags::empty());
            if flags.contains(FieldFlags::PRIVATE) {
                return false;
            }
            if flags.contains(FieldFlags::OWNER_ONLY) && !is_owner {
                return false;
            }
            if flags.contains(FieldFlags::VIEW) && !in_view {
                return false;
            }
            true
        }
    };

    for ent in &batch.updated {
        let is_owner = owner_entity == Some(ent.entity_id);
        let in_view = is_owner || view.has(ent.entity_id);

        // Fast-path 1: If entity is not in view and not owned:
        if !in_view {
            if !schema_has_unrestricted {
                // Whole schema has only restricted fields -> 0 fields can pass!
                continue;
            }
            let has_unrestricted = ent.patches.iter().any(|p| {
                if (p.field_idx as usize) < 64 {
                    let bit = 1u64 << p.field_idx;
                    (restricted_mask & bit) == 0
                } else {
                    let flags = desc
                        .fields
                        .get(p.field_idx as usize)
                        .map(|f| f.field_flags())
                        .unwrap_or(FieldFlags::empty());
                    !flags.intersects(FieldFlags::PRIVATE | FieldFlags::OWNER_ONLY | FieldFlags::VIEW)
                }
            });
            if !has_unrestricted {
                continue;
            }
        }

        // Fast-path 2: If client owns the entity and schema has no private fields,
        // all patches pass without per-patch filtering.
        if is_owner && private_mask == 0 {
            if out_idx < old_len {
                out.updated[out_idx].entity_id = ent.entity_id;
                out.updated[out_idx].patches.clear();
                out.updated[out_idx].patches.extend_from_slice(&ent.patches);
                out_idx += 1;
            } else {
                out.updated.push(ent.clone());
                out_idx += 1;
            }
            continue;
        }

        // Filtered path: recycle existing EntityPatch and Vec<FieldPatch> capacity
        if out_idx < old_len {
            out.updated[out_idx].entity_id = ent.entity_id;
            out.updated[out_idx].patches.clear();
            for patch in &ent.patches {
                if check_patch(patch, is_owner, in_view) {
                    out.updated[out_idx].patches.push(patch.clone());
                }
            }
            if !out.updated[out_idx].patches.is_empty() {
                out_idx += 1;
            }
        } else {
            let mut patches = Vec::with_capacity(ent.patches.len());
            for patch in &ent.patches {
                if check_patch(patch, is_owner, in_view) {
                    patches.push(patch.clone());
                }
            }
            if !patches.is_empty() {
                out.updated.push(EntityPatch {
                    entity_id: ent.entity_id,
                    patches,
                });
                out_idx += 1;
            }
        }
    }

    out.updated.truncate(out_idx);
}

/// Filter a [`DynamicDeltaBatch`] for a single client's [`StateView`] and `owner_entity`.
pub fn filter_batch_for_view(
    batch: &DynamicDeltaBatch,
    desc: &SchemaDescriptor,
    view: &StateView,
    owner_entity: Option<u32>,
) -> DynamicDeltaBatch {
    let mut out = DynamicDeltaBatch {
        tick: batch.tick,
        ack_seq: batch.ack_seq,
        updated: Vec::with_capacity(batch.updated.len()),
        removed: Vec::with_capacity(batch.removed.len()),
    };
    filter_batch_for_view_into(batch, desc, view, owner_entity, &mut out);
    out
}
