//! `StateTracker`, `MapTracker`, and shared `EntityMapCore` scratch-reusing state trackers.

use rustc_hash::{FxHashMap, FxHashSet};

use super::{OP_REMOVE, SplitPatch, StateSync, StateView, Syncable};
use crate::ctx::NetCtx;

/// Tracks previous tick state and flushes reliable patches before unreliable patches (Colyseus order).
#[derive(Debug, Clone, Default)]
pub struct StateTracker<T: StateSync> {
    pub state: T,
    pub(super) prev: T,
    entity_id: i32,
    rel_scratch: Vec<u8>,
    unrel_scratch: Vec<u8>,
}

impl<T: StateSync> StateTracker<T> {
    /// Track a single room-level object (entity id `0`).
    pub fn new(initial: T) -> Self {
        Self::for_entity(0, initial)
    }

    pub fn for_entity(entity_id: i32, initial: T) -> Self {
        T::register();
        Self {
            prev: initial.clone(),
            state: initial,
            entity_id,
            rel_scratch: Vec::new(),
            unrel_scratch: Vec::new(),
        }
    }

    /// Compute reliable/unreliable delta against the last flushed snapshot and advance `prev`.
    pub fn take_split(&mut self) -> SplitPatch {
        let mut rel = Vec::new();
        let mut unrel = Vec::new();
        self.state
            .diff_and_sync(self.entity_id, &mut self.prev, &mut rel, &mut unrel);
        SplitPatch {
            reliable: (!rel.is_empty()).then_some(rel),
            unreliable: (!unrel.is_empty()).then_some(unrel),
        }
    }

    /// Flush reliable changes first, then unreliable changes, reusing scratch buffers (zero-alloc after warmup).
    /// Also dispatches any `Private<T>` fields directly to their owner clients.
    pub fn flush(&mut self, net: &NetCtx) -> bool {
        let mut changed = self.state.flush_private(
            self.entity_id,
            false,
            &mut self.prev,
            &mut self.rel_scratch,
            net,
        );
        self.rel_scratch.clear();
        self.unrel_scratch.clear();
        self.state.diff_and_sync(
            self.entity_id,
            &mut self.prev,
            &mut self.rel_scratch,
            &mut self.unrel_scratch,
        );
        if !self.rel_scratch.is_empty() {
            net.sync_reliable(&self.rel_scratch);
            changed = true;
        }
        if !self.unrel_scratch.is_empty() {
            net.sync(&self.unrel_scratch);
            changed = true;
        }
        changed
    }

    /// Flush `#[sync(view)]` fields per client in `view`, then broadcast public fields.
    pub fn flush_with_view(&mut self, net: &NetCtx, view: &StateView) -> bool {
        let mut changed = false;
        if T::has_view_fields() {
            for (&pid, entities) in view.grants() {
                let Some(&mask) = entities.get(&self.entity_id) else {
                    continue;
                };
                if mask == 0 {
                    continue;
                }
                self.rel_scratch.clear();
                self.unrel_scratch.clear();
                self.state.diff_view(
                    self.entity_id,
                    &self.prev,
                    mask,
                    &mut self.rel_scratch,
                    &mut self.unrel_scratch,
                );
                if !self.rel_scratch.is_empty() {
                    net.sync_to(pid, true, &self.rel_scratch);
                    changed = true;
                }
                if !self.unrel_scratch.is_empty() {
                    net.sync_to(pid, false, &self.unrel_scratch);
                    changed = true;
                }
            }
        }
        self.flush(net) || changed
    }

    /// Send a full reliable snapshot (including `Private<T>` fields owned by `pid`) to a newly joined player.
    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        let mut buf = self.state.snapshot_for(self.entity_id);
        self.state.snapshot_private_into(self.entity_id, pid, &mut buf);
        if !buf.is_empty() {
            net.sync_to(pid, true, &buf);
        }
    }

    /// Send a full reliable snapshot including `#[sync(view)]` fields granted to `pid` in `view`.
    pub fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, view: &StateView) {
        let mut buf = self.state.snapshot_for(self.entity_id);
        self.state.snapshot_private_into(self.entity_id, pid, &mut buf);
        let mask = view.mask_for(pid, self.entity_id);
        if mask != 0 {
            self.state.snapshot_view_into(self.entity_id, mask, &mut buf);
        }
        if !buf.is_empty() {
            net.sync_to(pid, true, &buf);
        }
    }
}

impl<T: StateSync> Syncable for StateTracker<T> {
    #[inline]
    fn send_snapshot_to(&self, net: &NetCtx, pid: i32) {
        self.send_snapshot(net, pid);
    }

    #[inline]
    fn flush_to(&mut self, net: &NetCtx) -> bool {
        self.flush(net)
    }

    #[inline]
    fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, view: &StateView) {
        self.send_snapshot_with_view(net, pid, view);
    }

    #[inline]
    fn flush_with_view(&mut self, net: &NetCtx, view: &StateView) -> bool {
        self.flush_with_view(net, view)
    }
}

/// Shared entity map + reusable scratch buffers backing both [`MapTracker`] and [`super::PrivateMap`].
#[derive(Debug, Clone)]
pub(super) struct EntityMapCore<T: StateSync> {
    pub entries: FxHashMap<i32, StateTracker<T>>,
    pub pending_adds: FxHashSet<i32>,
    pub pending_removes: FxHashSet<i32>,
    pub order_scratch: Vec<i32>,
    pub rel_scratch: Vec<u8>,
    pub unrel_scratch: Vec<u8>,
    pub priv_scratch: Vec<u8>,
}

impl<T: StateSync> Default for EntityMapCore<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: StateSync> EntityMapCore<T> {
    pub fn new() -> Self {
        T::register();
        Self {
            entries: FxHashMap::default(),
            pending_adds: FxHashSet::default(),
            pending_removes: FxHashSet::default(),
            order_scratch: Vec::new(),
            rel_scratch: Vec::new(),
            unrel_scratch: Vec::new(),
            priv_scratch: Vec::new(),
        }
    }

    pub fn insert(&mut self, id: i32, initial: T) {
        self.pending_removes.remove(&id);
        self.pending_adds.insert(id);
        self.entries.insert(id, StateTracker::for_entity(id, initial));
    }

    pub fn remove(&mut self, id: i32) -> Option<T> {
        let removed = self.entries.remove(&id).map(|t| t.state);
        if removed.is_some() {
            self.pending_adds.remove(&id);
            self.pending_removes.insert(id);
        }
        removed
    }

    #[inline]
    pub fn get(&self, id: i32) -> Option<&T> {
        self.entries.get(&id).map(|t| &t.state)
    }

    #[inline]
    pub fn get_mut(&mut self, id: i32) -> Option<&mut T> {
        self.entries.get_mut(&id).map(|t| &mut t.state)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Colyseus-style entity/player map tracker: emits reliable `Add`/`Remove`/reliable fields
/// before unreliable field updates (e.g. `x, y, z`).
#[derive(Debug, Clone, Default)]
pub struct MapTracker<T: StateSync> {
    core: EntityMapCore<T>,
}

impl<T: StateSync> MapTracker<T> {
    pub fn new() -> Self {
        Self {
            core: EntityMapCore::new(),
        }
    }

    pub fn insert(&mut self, id: i32, initial: T) {
        self.core.insert(id, initial);
    }

    pub fn remove(&mut self, id: i32) -> Option<T> {
        self.core.remove(id)
    }

    #[inline]
    pub fn get(&self, id: i32) -> Option<&T> {
        self.core.get(id)
    }

    #[inline]
    pub fn get_mut(&mut self, id: i32) -> Option<&mut T> {
        self.core.get_mut(id)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.core.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// Collect all pending removes, adds, and per-entity field deltas into caller buffers (zero-alloc steady state).
    pub fn take_split_into(&mut self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>) {
        let mut order = std::mem::take(&mut self.core.order_scratch);

        order.clear();
        order.extend(self.core.pending_removes.drain());
        order.sort_unstable();
        for &id in &order {
            rel.push(OP_REMOVE);
            rel.extend_from_slice(&id.to_le_bytes());
        }

        order.clear();
        order.extend(self.core.entries.keys().copied());
        order.sort_unstable();
        for &id in &order {
            let Some(tracker) = self.core.entries.get_mut(&id) else {
                continue;
            };
            if self.core.pending_adds.contains(&id) {
                tracker.state.snapshot_into(id, rel);
                tracker.prev.clone_from(&tracker.state);
            } else {
                tracker
                    .state
                    .diff_and_sync(id, &mut tracker.prev, rel, unrel);
            }
        }
        self.core.pending_adds.clear();
        self.core.order_scratch = order;
    }

    /// Collect all pending removes, adds, and per-entity field deltas split by reliability.
    pub fn take_split(&mut self) -> SplitPatch {
        let mut rel = Vec::new();
        let mut unrel = Vec::new();
        self.take_split_into(&mut rel, &mut unrel);
        SplitPatch {
            reliable: (!rel.is_empty()).then_some(rel),
            unreliable: (!unrel.is_empty()).then_some(unrel),
        }
    }

    /// Flush reliable `Remove`/`Add`/reliable fields first, then unreliable field updates in a single pass
    /// (zero-alloc scratch reuse). Any `Private<T>` fields are sent directly to their owner clients.
    pub fn flush(&mut self, net: &NetCtx) -> bool {
        let mut rel = std::mem::take(&mut self.core.rel_scratch);
        let mut unrel = std::mem::take(&mut self.core.unrel_scratch);
        let mut priv_buf = std::mem::take(&mut self.core.priv_scratch);
        let mut order = std::mem::take(&mut self.core.order_scratch);
        rel.clear();
        unrel.clear();

        order.clear();
        order.extend(self.core.pending_removes.drain());
        order.sort_unstable();
        for &id in &order {
            rel.push(OP_REMOVE);
            rel.extend_from_slice(&id.to_le_bytes());
        }

        let mut changed = !rel.is_empty();
        order.clear();
        order.extend(self.core.entries.keys().copied());
        order.sort_unstable();
        for &id in &order {
            let Some(tracker) = self.core.entries.get_mut(&id) else {
                continue;
            };
            let is_add = self.core.pending_adds.contains(&id);
            changed |= tracker.state.flush_private(
                id,
                is_add,
                &mut tracker.prev,
                &mut priv_buf,
                net,
            );
            if is_add {
                tracker.state.snapshot_into(id, &mut rel);
                tracker.prev.clone_from(&tracker.state);
            } else {
                tracker
                    .state
                    .diff_and_sync(id, &mut tracker.prev, &mut rel, &mut unrel);
            }
        }

        self.core.pending_adds.clear();
        if !rel.is_empty() {
            net.sync_reliable(&rel);
            changed = true;
        }
        if !unrel.is_empty() {
            net.sync(&unrel);
            changed = true;
        }
        self.core.rel_scratch = rel;
        self.core.unrel_scratch = unrel;
        self.core.priv_scratch = priv_buf;
        self.core.order_scratch = order;
        changed
    }

    /// Flush `#[sync(view)]` fields per client in `view`, then broadcast public removes/adds/diffs.
    pub fn flush_with_view(&mut self, net: &NetCtx, view: &StateView) -> bool {
        let mut changed = false;
        if T::has_view_fields() {
            let mut rel = std::mem::take(&mut self.core.rel_scratch);
            let mut unrel = std::mem::take(&mut self.core.unrel_scratch);
            let mut order = std::mem::take(&mut self.core.order_scratch);
            for (&pid, entities) in view.grants() {
                rel.clear();
                unrel.clear();
                order.clear();
                order.extend(entities.keys().copied());
                order.sort_unstable();
                for &entity_id in &order {
                    let mask = entities[&entity_id];
                    if mask == 0 {
                        continue;
                    }
                    let Some(tracker) = self.core.entries.get(&entity_id) else {
                        continue;
                    };
                    if self.core.pending_adds.contains(&entity_id) {
                        tracker.state.snapshot_view_into(entity_id, mask, &mut rel);
                    } else {
                        tracker.state.diff_view(
                            entity_id,
                            &tracker.prev,
                            mask,
                            &mut rel,
                            &mut unrel,
                        );
                    }
                }
                if !rel.is_empty() {
                    net.sync_to(pid, true, &rel);
                    changed = true;
                }
                if !unrel.is_empty() {
                    net.sync_to(pid, false, &unrel);
                    changed = true;
                }
            }
            self.core.rel_scratch = rel;
            self.core.unrel_scratch = unrel;
            self.core.order_scratch = order;
        }
        self.flush(net) || changed
    }

    /// Encode a full snapshot of all current entities for a newly joined player.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut ids: Vec<i32> = self.core.entries.keys().copied().collect();
        ids.sort_unstable();
        let mut buf = Vec::new();
        for id in ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                buf.extend(tracker.state.snapshot_for(id));
            }
        }
        buf
    }

    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        let mut ids: Vec<i32> = self.core.entries.keys().copied().collect();
        ids.sort_unstable();
        let mut snap = Vec::new();
        for &id in &ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                snap.extend(tracker.state.snapshot_for(id));
            }
        }
        for id in ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                tracker.state.snapshot_private_into(id, pid, &mut snap);
            }
        }
        if !snap.is_empty() {
            net.sync_to(pid, true, &snap);
        }
    }

    pub fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, view: &StateView) {
        let mut ids: Vec<i32> = self.core.entries.keys().copied().collect();
        ids.sort_unstable();
        let mut snap = Vec::new();
        for &id in &ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                snap.extend(tracker.state.snapshot_for(id));
            }
        }
        for id in ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                tracker.state.snapshot_private_into(id, pid, &mut snap);
                let mask = view.mask_for(pid, id);
                if mask != 0 {
                    tracker.state.snapshot_view_into(id, mask, &mut snap);
                }
            }
        }
        if !snap.is_empty() {
            net.sync_to(pid, true, &snap);
        }
    }
}

impl<T: StateSync> Syncable for MapTracker<T> {
    #[inline]
    fn send_snapshot_to(&self, net: &NetCtx, pid: i32) {
        self.send_snapshot(net, pid);
    }

    #[inline]
    fn flush_to(&mut self, net: &NetCtx) -> bool {
        self.flush(net)
    }

    #[inline]
    fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, view: &StateView) {
        self.send_snapshot_with_view(net, pid, view);
    }

    #[inline]
    fn flush_with_view(&mut self, net: &NetCtx, view: &StateView) -> bool {
        self.flush_with_view(net, view)
    }
}
