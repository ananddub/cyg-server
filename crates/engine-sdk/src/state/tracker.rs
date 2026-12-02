//! `StateTracker`, `MapTracker`, and shared `EntityMapCore` scratch-reusing state trackers.

use cyg_wire::bytes::BufMut as _;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{OP_REMOVE, SplitPatch, StateSync, StateView, Syncable};
use crate::ctx::NetCtx;

/// Tracks previous tick state and flushes reliable patches before unreliable patches (Colyseus order).
#[derive(Debug, Clone, Default)]
pub struct StateTracker<T: StateSync> {
    pub state: T,
    pub(super) prev: T,
    entity_id: i32,
    /// `for_entity` was used: the id is the caller's, a room never renumbers it.
    explicit: bool,
    rel_scratch: Vec<u8>,
    unrel_scratch: Vec<u8>,
}

impl<T: StateSync> StateTracker<T> {
    /// Track a single room-level object. In a room's `#[sync]` field its entity id is assigned automatically (right
    /// after the last `MapTracker` block, in field order: what the generated client expects); used on its own it is `0`.
    pub fn new(initial: T) -> Self {
        let mut t = Self::for_entity(0, initial);
        t.explicit = false;
        t
    }

    /// Track a single object under a fixed entity id (never renumbered by the room).
    pub fn for_entity(entity_id: i32, initial: T) -> Self {
        T::register();
        Self {
            explicit: true,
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
        if T::ENTITY_SECRET {
            debug_assert!(
                false,
                "StateTracker::flush called on #[sync(view_entity)] type; use flush_with_view"
            );
            return false;
        }
        self.flush_inner(net)
    }

    fn flush_inner(&mut self, net: &NetCtx) -> bool {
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
    pub fn flush_with_view(&mut self, net: &NetCtx, view: &mut StateView) -> bool {
        if T::ENTITY_SECRET {
            let mut changed = false;
            let mut pids = Vec::new();
            view.collect_pids(&mut pids);
            let mut exit_buf = Vec::new();
            for pid in pids {
                let eid = self.entity_id;
                view.take_force_exits_for(pid, &mut exit_buf, |id| id == eid);
                let forced = exit_buf.contains(&self.entity_id);
                let want = view
                    .visible_for(pid)
                    .is_some_and(|s| s.contains(&self.entity_id));
                let was_sent = view.sent_mut().get(&pid).is_some_and(|s| s.contains(&self.entity_id));

                self.rel_scratch.clear();
                self.unrel_scratch.clear();

                if forced || (was_sent && !want) {
                    self.rel_scratch.push(OP_REMOVE);
                    self.rel_scratch.put_i32_le(self.entity_id);
                    if let Some(s) = view.sent_mut().get_mut(&pid) {
                        s.remove(&self.entity_id);
                    }
                }
                let now_sent = view.sent_mut().get(&pid).is_some_and(|s| s.contains(&self.entity_id));
                if want && !now_sent {
                    self.state.snapshot_into(self.entity_id, &mut self.rel_scratch);
                    self.state
                        .snapshot_private_into(self.entity_id, pid, &mut self.rel_scratch);
                    let mask = view.mask_for(pid, self.entity_id);
                    if mask != 0 {
                        self.state
                            .snapshot_view_into(self.entity_id, mask, &mut self.rel_scratch);
                    }
                    view.sent_mut().entry(pid).or_default().insert(self.entity_id);
                } else if want && now_sent && T::has_view_fields() {
                    let mask = view.mask_for(pid, self.entity_id);
                    if mask != 0 {
                        self.state.diff_view(
                            self.entity_id,
                            &self.prev,
                            mask,
                            &mut self.rel_scratch,
                            &mut self.unrel_scratch,
                        );
                    }
                }
                if !self.rel_scratch.is_empty() {
                    net.sync_to(pid, true, &self.rel_scratch);
                    changed = true;
                }
                if !self.unrel_scratch.is_empty() {
                    net.sync_to(pid, false, &self.unrel_scratch);
                    changed = true;
                }
            }

            self.rel_scratch.clear();
            self.unrel_scratch.clear();
            self.state.diff_and_sync(
                self.entity_id,
                &mut self.prev,
                &mut self.rel_scratch,
                &mut self.unrel_scratch,
            );
            if !self.rel_scratch.is_empty() || !self.unrel_scratch.is_empty() {
                for pid in view
                    .sent_mut()
                    .iter()
                    .filter_map(|(&pid, s)| s.contains(&self.entity_id).then_some(pid))
                {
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
            return changed;
        }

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
        self.flush_inner(net) || changed
    }

    /// Send a full reliable snapshot (including `Private<T>` fields owned by `pid`) to a newly joined player.
    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        if T::ENTITY_SECRET {
            debug_assert!(
                false,
                "StateTracker::send_snapshot called on #[sync(view_entity)] type; use send_snapshot_with_view"
            );
            return;
        }
        let mut buf = self.state.snapshot_for(self.entity_id);
        self.state.snapshot_private_into(self.entity_id, pid, &mut buf);
        if !buf.is_empty() {
            net.sync_to(pid, true, &buf);
        }
    }

    /// Send a full reliable snapshot including `#[sync(view)]` fields granted to `pid` in `view`.
    pub fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, view: &StateView) {
        if T::ENTITY_SECRET {
            let visible = view
                .visible_for(pid)
                .is_some_and(|s| s.contains(&self.entity_id));
            if !visible {
                if let Some(s) = view.sent_borrow_mut().get_mut(&pid) {
                    s.remove(&self.entity_id);
                }
                return;
            }
            view.sent_borrow_mut()
                .entry(pid)
                .or_default()
                .insert(self.entity_id);
        }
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
    fn entity_kind(&self) -> super::EntityKind {
        super::EntityKind::Singleton
    }

    #[inline]
    fn bind_entity_id(&mut self, base: i32) {
        if !self.explicit {
            self.entity_id = base;
        }
    }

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
    fn flush_with_view(&mut self, net: &NetCtx, view: &mut StateView) -> bool {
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

    /// Renumber every entity by `delta` (a map moving to another id block).
    pub fn shift_ids(&mut self, delta: i32) {
        self.entries = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(id, mut t)| {
                t.entity_id = id + delta;
                (id + delta, t)
            })
            .collect();
        self.pending_adds = self.pending_adds.drain().map(|i| i + delta).collect();
        self.pending_removes = self.pending_removes.drain().map(|i| i + delta).collect();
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
#[derive(Debug, Clone)]
pub struct MapTracker<T: StateSync> {
    core: EntityMapCore<T>,
    secret: bool,
    /// First wire id of this map's block (set by [`super::bind_entity_ids`]); `insert(id)` puts `id` at `base + id`.
    base: i32,
    /// Numbered by a room (keys must then stay inside the block).
    bound: bool,
    /// `raw_ids()`: keys are wire ids chosen by the caller; a room never offsets this map.
    raw: bool,
    pid_scratch: Vec<i32>,
    exit_scratch: Vec<i32>,
    enter_scratch: Vec<i32>,
    client_rel_scratch: Vec<u8>,
    client_unrel_scratch: Vec<u8>,
    diff_slices_scratch: Vec<(i32, usize, usize, usize, usize)>,
}

impl<T: StateSync> Default for MapTracker<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: StateSync> MapTracker<T> {
    pub fn new() -> Self {
        Self {
            core: EntityMapCore::new(),
            secret: T::ENTITY_SECRET,
            base: 0,
            bound: false,
            raw: false,
            pid_scratch: Vec::new(),
            exit_scratch: Vec::new(),
            enter_scratch: Vec::new(),
            client_rel_scratch: Vec::new(),
            client_unrel_scratch: Vec::new(),
            diff_slices_scratch: Vec::new(),
        }
    }

    /// Keys are final wire ids (you place this map in the id space yourself, e.g. `CAR_BASE + n`): a room never
    /// offsets it. Counterpart of [`StateTracker::for_entity`] for maps.
    #[inline]
    pub fn raw_ids(mut self) -> Self {
        self.raw = true;
        self
    }

    /// Opt this map into whole-entity default-deny secrecy even if `T` does not have `#[sync(view_entity)]`.
    #[inline]
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Returns `true` if this map gates entity existence per client via [`StateView`].
    #[inline]
    pub fn is_secret(&self) -> bool {
        self.secret
    }

    /// Add entity `id` (its index inside this map; `0 <= id < ENTITY_SPAN`). On the wire it is `wire_id(id)`.
    pub fn insert(&mut self, id: i32, initial: T) {
        debug_assert!(
            !self.bound || (0..super::ENTITY_SPAN).contains(&id),
            "MapTracker key {id} is outside its id block (0..{}): the client would read it as another map",
            super::ENTITY_SPAN
        );
        self.core.insert(self.base + id, initial);
    }

    pub fn remove(&mut self, id: i32) -> Option<T> {
        self.core.remove(self.base + id)
    }

    #[inline]
    pub fn get(&self, id: i32) -> Option<&T> {
        self.core.get(self.base + id)
    }

    #[inline]
    pub fn get_mut(&mut self, id: i32) -> Option<&mut T> {
        self.core.get_mut(self.base + id)
    }

    /// The entity id `id` has on the wire (and in a `StateView`): `block * ENTITY_SPAN + id`.
    #[inline]
    pub fn wire_id(&self, id: i32) -> i32 {
        self.base + id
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
            rel.put_i32_le(id);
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
        if self.is_secret() {
            debug_assert!(
                false,
                "MapTracker::flush called on #[sync(view_entity)] / secret map; use flush_with_view"
            );
            return false;
        }
        self.flush_inner(net)
    }

    fn flush_inner(&mut self, net: &NetCtx) -> bool {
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
            rel.put_i32_le(id);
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

    /// Flush `#[sync(view)]` fields per client in `view`, then broadcast public removes/adds/diffs
    /// (or gate whole-entity visibility when `self.is_secret()` is `true`).
    pub fn flush_with_view(&mut self, net: &NetCtx, view: &mut StateView) -> bool {
        if self.is_secret() {
            return self.flush_secret_with_view(net, view);
        }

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
        self.flush_inner(net) || changed
    }

    fn flush_secret_with_view(&mut self, net: &NetCtx, view: &mut StateView) -> bool {
        let mut changed = false;
        let mut pids = std::mem::take(&mut self.pid_scratch);
        let mut exits = std::mem::take(&mut self.exit_scratch);
        let mut enters = std::mem::take(&mut self.enter_scratch);
        let mut client_rel = std::mem::take(&mut self.client_rel_scratch);
        let mut client_unrel = std::mem::take(&mut self.client_unrel_scratch);
        let mut rel_shared = std::mem::take(&mut self.core.rel_scratch);
        let mut unrel_shared = std::mem::take(&mut self.core.unrel_scratch);
        let mut order = std::mem::take(&mut self.core.order_scratch);
        let mut diff_slices = std::mem::take(&mut self.diff_slices_scratch);

        view.collect_pids(&mut pids);

        let mut entered_pairs: Vec<(i32, i32)> = Vec::new();
        if T::has_view_fields() {
            // Pass 1 (before diff_and_sync mutates `prev` of view fields):
            // emit Exits, Enters, and view-field diffs for staying entities.
            for &pid in &pids {
                client_rel.clear();
                client_unrel.clear();
                exits.clear();
                enters.clear();

                view.take_force_exits_for(pid, &mut exits, |id| {
                    self.core.entries.contains_key(&id) || self.core.pending_removes.contains(&id)
                });
                {
                    let vis = view.visible_for(pid);
                    let sent_borrow = view.sent_borrow();
                    if let Some(sent_set) = sent_borrow.get(&pid) {
                        for &id in sent_set {
                            if self.core.pending_removes.contains(&id)
                                || (self.core.entries.contains_key(&id)
                                    && !vis.is_some_and(|v| v.contains(&id)))
                            {
                                exits.push(id);
                            }
                        }
                    }
                }
                exits.sort_unstable();
                exits.dedup();
                for &id in &exits {
                    if self.core.pending_removes.contains(&id)
                        || self.core.entries.contains_key(&id)
                    {
                        client_rel.push(OP_REMOVE);
                        client_rel.put_i32_le(id);
                        if let Some(sent_set) = view.sent_mut().get_mut(&pid) {
                            sent_set.remove(&id);
                        }
                    }
                }

                if let Some(vis) = view.visible_for(pid) {
                    let sent_borrow = view.sent_borrow();
                    let sent_set = sent_borrow.get(&pid);
                    for &id in vis {
                        if self.core.entries.contains_key(&id)
                            && (!sent_set.is_some_and(|s| s.contains(&id))
                                || self.core.pending_adds.contains(&id))
                        {
                            enters.push(id);
                        }
                    }
                }
                enters.sort_unstable();
                for &id in &enters {
                    if let Some(tracker) = self.core.entries.get(&id) {
                        tracker.state.snapshot_into(id, &mut client_rel);
                        tracker
                            .state
                            .snapshot_private_into(id, pid, &mut client_rel);
                        let mask = view.mask_for(pid, id);
                        if mask != 0 {
                            tracker
                                .state
                                .snapshot_view_into(id, mask, &mut client_rel);
                        }
                        view.sent_mut().entry(pid).or_default().insert(id);
                        entered_pairs.push((pid, id));
                    }
                }

                if let Some(entities) = view.grants().get(&pid) {
                    let vis = view.visible_for(pid);
                    let sent_borrow = view.sent_borrow();
                    let sent_set = sent_borrow.get(&pid);
                    order.clear();
                    order.extend(entities.keys().copied());
                    order.sort_unstable();
                    for &id in &order {
                        if self.core.pending_adds.contains(&id)
                            || enters.binary_search(&id).is_ok()
                        {
                            continue;
                        }
                        if vis.is_some_and(|v| v.contains(&id))
                            && sent_set.is_some_and(|s| s.contains(&id))
                            && let Some(tracker) = self.core.entries.get(&id)
                        {
                            let mask = entities[&id];
                            if mask != 0 {
                                tracker.state.diff_view(
                                    id,
                                    &tracker.prev,
                                    mask,
                                    &mut client_rel,
                                    &mut client_unrel,
                                );
                            }
                        }
                    }
                }

                if !client_rel.is_empty() {
                    net.sync_to(pid, true, &client_rel);
                    changed = true;
                }
                if !client_unrel.is_empty() {
                    net.sync_to(pid, false, &client_unrel);
                    changed = true;
                }
            }
        }

        // Compute per-entity public diffs once into shared scratch buffers and advance `prev`.
        rel_shared.clear();
        unrel_shared.clear();
        diff_slices.clear();
        order.clear();
        order.extend(self.core.entries.keys().copied());
        order.sort_unstable();
        for &id in &order {
            let Some(tracker) = self.core.entries.get_mut(&id) else {
                continue;
            };
            if self.core.pending_adds.contains(&id) {
                tracker.prev.clone_from(&tracker.state);
            } else {
                let rs = rel_shared.len();
                let us = unrel_shared.len();
                tracker
                    .state
                    .diff_and_sync(id, &mut tracker.prev, &mut rel_shared, &mut unrel_shared);
                let re = rel_shared.len();
                let ue = unrel_shared.len();
                if re > rs || ue > us {
                    diff_slices.push((id, rs, re, us, ue));
                }
            }
        }

        if T::has_view_fields() {
            // Pass 2: send public diffs to staying clients.
            if !diff_slices.is_empty() {
                for &pid in &pids {
                    client_rel.clear();
                    client_unrel.clear();
                    let vis = view.visible_for(pid);
                    let sent_borrow = view.sent_borrow();
                    let sent_set = sent_borrow.get(&pid);
                    for &(id, rs, re, us, ue) in &diff_slices {
                        if entered_pairs.contains(&(pid, id)) {
                            continue;
                        }
                        if vis.is_some_and(|v| v.contains(&id))
                            && sent_set.is_some_and(|s| s.contains(&id))
                        {
                            if re > rs {
                                client_rel.extend_from_slice(&rel_shared[rs..re]);
                            }
                            if ue > us {
                                client_unrel.extend_from_slice(&unrel_shared[us..ue]);
                            }
                        }
                    }
                    if !client_rel.is_empty() {
                        net.sync_to(pid, true, &client_rel);
                        changed = true;
                    }
                    if !client_unrel.is_empty() {
                        net.sync_to(pid, false, &client_unrel);
                        changed = true;
                    }
                }
            }
        } else {
            // Single-pass fast path when there are no `#[sync(view)]` fields.
            for &pid in &pids {
                client_rel.clear();
                client_unrel.clear();
                exits.clear();
                enters.clear();

                view.take_force_exits_for(pid, &mut exits, |id| {
                    self.core.entries.contains_key(&id) || self.core.pending_removes.contains(&id)
                });
                {
                    let vis = view.visible_for(pid);
                    let sent_borrow = view.sent_borrow();
                    if let Some(sent_set) = sent_borrow.get(&pid) {
                        for &id in sent_set {
                            if self.core.pending_removes.contains(&id)
                                || (self.core.entries.contains_key(&id)
                                    && !vis.is_some_and(|v| v.contains(&id)))
                            {
                                exits.push(id);
                            }
                        }
                    }
                }
                exits.sort_unstable();
                exits.dedup();
                for &id in &exits {
                    if self.core.pending_removes.contains(&id)
                        || self.core.entries.contains_key(&id)
                    {
                        client_rel.push(OP_REMOVE);
                        client_rel.put_i32_le(id);
                        if let Some(sent_set) = view.sent_mut().get_mut(&pid) {
                            sent_set.remove(&id);
                        }
                    }
                }

                if let Some(vis) = view.visible_for(pid) {
                    let sent_borrow = view.sent_borrow();
                    let sent_set = sent_borrow.get(&pid);
                    for &id in vis {
                        if self.core.entries.contains_key(&id)
                            && (!sent_set.is_some_and(|s| s.contains(&id))
                                || self.core.pending_adds.contains(&id))
                        {
                            enters.push(id);
                        }
                    }
                }
                enters.sort_unstable();
                for &id in &enters {
                    if let Some(tracker) = self.core.entries.get(&id) {
                        tracker.state.snapshot_into(id, &mut client_rel);
                        tracker
                            .state
                            .snapshot_private_into(id, pid, &mut client_rel);
                        view.sent_mut().entry(pid).or_default().insert(id);
                        entered_pairs.push((pid, id));
                    }
                }

                if !diff_slices.is_empty() {
                    let vis = view.visible_for(pid);
                    let sent_borrow = view.sent_borrow();
                    let sent_set = sent_borrow.get(&pid);
                    for &(id, rs, re, us, ue) in &diff_slices {
                        if enters.binary_search(&id).is_ok() {
                            continue;
                        }
                        if vis.is_some_and(|v| v.contains(&id))
                            && sent_set.is_some_and(|s| s.contains(&id))
                        {
                            if re > rs {
                                client_rel.extend_from_slice(&rel_shared[rs..re]);
                            }
                            if ue > us {
                                client_unrel.extend_from_slice(&unrel_shared[us..ue]);
                            }
                        }
                    }
                }

                if !client_rel.is_empty() {
                    net.sync_to(pid, true, &client_rel);
                    changed = true;
                }
                if !client_unrel.is_empty() {
                    net.sync_to(pid, false, &client_unrel);
                    changed = true;
                }
            }
        }

        self.core.pending_adds.clear();
        self.core.pending_removes.clear();

        self.pid_scratch = pids;
        self.exit_scratch = exits;
        self.enter_scratch = enters;
        self.client_rel_scratch = client_rel;
        self.client_unrel_scratch = client_unrel;
        self.core.rel_scratch = rel_shared;
        self.core.unrel_scratch = unrel_shared;
        self.core.order_scratch = order;
        self.diff_slices_scratch = diff_slices;
        changed
    }

    /// Encode a full snapshot of all current entities for a newly joined player.
    ///
    /// For `#[sync(view_entity)]` / secret maps, use [`MapTracker::snapshot_for_client`].
    pub fn snapshot(&self) -> Vec<u8> {
        if self.is_secret() {
            debug_assert!(
                false,
                "MapTracker::snapshot called on #[sync(view_entity)] / secret map; use snapshot_for_client"
            );
            return Vec::new();
        }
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

    /// Encode a snapshot of only the entities visible to `pid` in `view` (including private and granted view fields).
    pub fn snapshot_for_client(&self, view: &StateView, pid: i32) -> Vec<u8> {
        let mut ids: Vec<i32> = if self.is_secret() {
            view.visible_for(pid)
                .map(|vis| {
                    vis.iter()
                        .copied()
                        .filter(|id| self.core.entries.contains_key(id))
                        .collect()
                })
                .unwrap_or_default()
        } else {
            self.core.entries.keys().copied().collect()
        };
        ids.sort_unstable();
        let mut snap = Vec::new();
        for &id in &ids {
            if let Some(tracker) = self.core.entries.get(&id) {
                tracker.state.snapshot_into(id, &mut snap);
                tracker.state.snapshot_private_into(id, pid, &mut snap);
                let mask = view.mask_for(pid, id);
                if mask != 0 {
                    tracker.state.snapshot_view_into(id, mask, &mut snap);
                }
            }
        }
        snap
    }

    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        if self.is_secret() {
            debug_assert!(
                false,
                "MapTracker::send_snapshot called on #[sync(view_entity)] / secret map; use send_snapshot_with_view"
            );
            return;
        }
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
        if self.is_secret() {
            let mut ids: Vec<i32> = view
                .visible_for(pid)
                .map(|vis| {
                    vis.iter()
                        .copied()
                        .filter(|id| self.core.entries.contains_key(id))
                        .collect()
                })
                .unwrap_or_default();
            ids.sort_unstable();

            {
                let mut sent = view.sent_borrow_mut();
                if let Some(sent_set) = sent.get_mut(&pid) {
                    sent_set.retain(|id| !self.core.entries.contains_key(id));
                }
                if !ids.is_empty() {
                    let sent_set = sent.entry(pid).or_default();
                    for &id in &ids {
                        sent_set.insert(id);
                    }
                }
            }

            let mut snap = Vec::new();
            for &id in &ids {
                if let Some(tracker) = self.core.entries.get(&id) {
                    tracker.state.snapshot_into(id, &mut snap);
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
            return;
        }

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
    fn entity_kind(&self) -> super::EntityKind {
        super::EntityKind::Map
    }

    fn bind_entity_id(&mut self, base: i32) {
        if self.raw {
            return;
        }
        self.bound = true;
        let delta = base - self.base;
        if delta != 0 {
            self.core.shift_ids(delta);
            self.base = base;
        }
    }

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
    fn flush_with_view(&mut self, net: &NetCtx, view: &mut StateView) -> bool {
        self.flush_with_view(net, view)
    }
}
