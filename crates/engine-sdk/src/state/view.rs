//! Per-client entity visibility filter (`StateView`) for `#[sync(view)]` / `#[sync(view = tag)]`
//! and whole-entity secrecy (`#[sync(view_entity)]`).

use std::cell::RefCell;

use rustc_hash::{FxHashMap, FxHashSet};


/// Anything usable as an entity id in [`StateView`] calls: `i32`, [`crate::Client`] or `&Client`
/// (e.g. `view.show(viewer, target_client)` for per-player entities keyed by player id).
pub trait IntoEntityId {
    fn entity_id(self) -> i32;
}

impl IntoEntityId for i32 {
    #[inline]
    fn entity_id(self) -> i32 {
        self
    }
}

impl IntoEntityId for crate::Client {
    #[inline]
    fn entity_id(self) -> i32 {
        self.id()
    }
}

impl IntoEntityId for &crate::Client {
    #[inline]
    fn entity_id(self) -> i32 {
        self.id()
    }
}

/// Per-client entity visibility filter (Colyseus `StateView` parity for `#[sync(view)]` /
/// `#[sync(view = tag)]` fields and `#[sync(view_entity)]` whole-entity secrecy).
///
/// Supports up to 64 distinct view tags (`0..64`).
///
/// For `#[sync(view_entity)]` types, visibility is **default-deny**: an entity is hidden from a
/// client until [`StateView::show`] (or [`StateView::show_many`] / [`StateView::set_visible`]) is
/// called. Calling [`StateView::allow`] / [`StateView::allow_tag`] only grants `#[sync(view)]`
/// fields and does **not** make a secret entity visible.
#[derive(Debug, Clone, Default)]
pub struct StateView {
    grants: FxHashMap<i32, FxHashMap<i32, u64>>,
    visible: FxHashMap<i32, FxHashSet<i32>>,
    sent: RefCell<FxHashMap<i32, FxHashSet<i32>>>,
    force_exit: FxHashMap<i32, FxHashSet<i32>>,
    scratch_set: FxHashSet<i32>,
}

impl StateView {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Make `entity_id` visible to `client` (for `#[sync(view_entity)]` maps).
    ///
    /// Returns `true` if `entity_id` was not already in `client`'s visible set.
    #[inline]
    pub fn show(&mut self, client: crate::Client, entity_id: impl IntoEntityId) -> bool {
        let entity_id = entity_id.entity_id();
        self.visible.entry(client.id()).or_default().insert(entity_id)
    }

    /// Hide `entity_id` from `client` and clear all `#[sync(view)]` tag grants for it.
    ///
    /// On the next `flush_with_view`, `OP_REMOVE` is sent to `client` if `client` currently
    /// holds `entity_id`. Returns `true` if `entity_id` was previously visible to `client`.
    #[inline]
    pub fn hide(&mut self, client: crate::Client, entity_id: impl IntoEntityId) -> bool {
        let entity_id = entity_id.entity_id();
        let pid = client.id();
        let was_visible = self
            .visible
            .get_mut(&pid)
            .is_some_and(|s| s.remove(&entity_id));
        if let Some(entities) = self.grants.get_mut(&pid) {
            entities.remove(&entity_id);
        }
        if self
            .sent
            .get_mut()
            .get(&pid)
            .is_some_and(|s| s.contains(&entity_id))
        {
            self.force_exit.entry(pid).or_default().insert(entity_id);
        }
        was_visible
    }

    /// Alias of [`StateView::hide`].
    #[inline]
    pub fn revoke_entity(&mut self, client: crate::Client, entity_id: impl IntoEntityId) -> bool {
        let entity_id = entity_id.entity_id();
        self.hide(client, entity_id)
    }

    /// Replace `client`'s visible entity set with `ids`.
    ///
    /// Entities that exit `client`'s visible set also have their `#[sync(view)]` tag grants
    /// cleared and receive `OP_REMOVE` on the next `flush_with_view`.
    pub fn show_many(&mut self, client: crate::Client, ids: impl IntoIterator<Item = i32>) {
        let pid = client.id();
        self.scratch_set.clear();
        self.scratch_set.extend(ids);

        let vis = self.visible.entry(pid).or_default();
        let grants = self.grants.get_mut(&pid);
        let sent = self.sent.get_mut().get(&pid);

        let mut grants_opt = grants;
        for &old_id in vis.iter() {
            if !self.scratch_set.contains(&old_id) {
                if let Some(g) = grants_opt.as_deref_mut() {
                    g.remove(&old_id);
                }
                if sent.is_some_and(|s| s.contains(&old_id)) {
                    self.force_exit.entry(pid).or_default().insert(old_id);
                }
            }
        }

        std::mem::swap(vis, &mut self.scratch_set);
        self.scratch_set.clear();
    }

    /// Zero-alloc AOI helper: replace `client`'s visible entity set with `ids`.
    #[inline]
    pub fn set_visible(&mut self, client: crate::Client, ids: &[i32]) {
        self.show_many(client, ids.iter().copied());
    }

    /// Returns `true` if `entity_id` is currently in `client`'s visible set.
    #[inline]
    pub fn is_visible(&self, client: crate::Client, entity_id: impl IntoEntityId) -> bool {
        let entity_id = entity_id.entity_id();
        self.visible
            .get(&client.id())
            .is_some_and(|s| s.contains(&entity_id))
    }

    /// Grant `client` visibility to `#[sync(view)]` (tag `0`) fields of `entity_id`.
    ///
    /// Note: for `#[sync(view_entity)]` types this only grants the field tag; call
    /// [`StateView::show`] to make the entity itself visible.
    #[inline]
    pub fn allow(&mut self, client: crate::Client, entity_id: impl IntoEntityId) {
        let entity_id = entity_id.entity_id();
        self.allow_tag(client, entity_id, 0);
    }

    /// Grant `client` visibility to `#[sync(view = tag)]` fields of `entity_id` (`tag < 64`).
    #[inline]
    pub fn allow_tag(&mut self, client: crate::Client, entity_id: impl IntoEntityId, tag: u8) {
        let entity_id = entity_id.entity_id();
        assert!(tag < 64, "StateView tag must be < 64, got {tag}");
        let mask = self
            .grants
            .entry(client.id())
            .or_default()
            .entry(entity_id)
            .or_insert(0);
        *mask |= 1u64 << tag;
    }

    /// Revoke all `#[sync(view)]` visibility of `entity_id` from `client`.
    #[inline]
    pub fn revoke(&mut self, client: crate::Client, entity_id: impl IntoEntityId) {
        let entity_id = entity_id.entity_id();
        if let Some(entities) = self.grants.get_mut(&client.id()) {
            entities.remove(&entity_id);
        }
    }

    /// Revoke a specific `tag` (`0..64`) of `entity_id` from `client`.
    #[inline]
    pub fn revoke_tag(&mut self, client: crate::Client, entity_id: impl IntoEntityId, tag: u8) {
        let entity_id = entity_id.entity_id();
        assert!(tag < 64, "StateView tag must be < 64, got {tag}");
        if let Some(entities) = self.grants.get_mut(&client.id())
            && let Some(mask) = entities.get_mut(&entity_id)
        {
            *mask &= !(1u64 << tag);
            if *mask == 0 {
                entities.remove(&entity_id);
            }
        }
    }

    /// Remove all visibility state (grants, visible, sent, pending exits) for a disconnected `client`.
    #[inline]
    pub fn remove_client(&mut self, client: crate::Client) {
        let pid = client.id();
        self.grants.remove(&pid);
        self.visible.remove(&pid);
        self.sent.get_mut().remove(&pid);
        self.force_exit.remove(&pid);
    }

    /// Returns `true` if `client` has any view grant for `entity_id`.
    #[inline]
    pub fn has(&self, client: crate::Client, entity_id: impl IntoEntityId) -> bool {
        let entity_id = entity_id.entity_id();
        self.mask_for(client.id(), entity_id) != 0
    }

    /// Returns `true` if `client` has `tag` visibility for `entity_id`.
    #[inline]
    pub fn has_tag(&self, client: crate::Client, entity_id: impl IntoEntityId, tag: u8) -> bool {
        let entity_id = entity_id.entity_id();
        tag < 64 && (self.mask_for(client.id(), entity_id) & (1u64 << tag)) != 0
    }

    #[inline]
    pub(super) fn mask_for(&self, pid: i32, entity_id: i32) -> u64 {
        self.grants
            .get(&pid)
            .and_then(|m| m.get(&entity_id))
            .copied()
            .unwrap_or(0)
    }

    #[inline]
    pub(super) fn grants(&self) -> &FxHashMap<i32, FxHashMap<i32, u64>> {
        &self.grants
    }

    #[inline]
    pub(super) fn visible_for(&self, pid: i32) -> Option<&FxHashSet<i32>> {
        self.visible.get(&pid)
    }

    #[inline]
    pub(super) fn collect_pids(&self, out: &mut Vec<i32>) {
        out.clear();
        out.extend(self.visible.keys().copied());
        let sent = self.sent.borrow();
        for &pid in sent.keys() {
            if !self.visible.contains_key(&pid) {
                out.push(pid);
            }
        }
        for &pid in self.force_exit.keys() {
            if !self.visible.contains_key(&pid) && !sent.contains_key(&pid) {
                out.push(pid);
            }
        }
        out.sort_unstable();
    }

    #[inline]
    pub(super) fn sent_mut(&mut self) -> &mut FxHashMap<i32, FxHashSet<i32>> {
        self.sent.get_mut()
    }

    #[inline]
    pub(super) fn sent_borrow(&self) -> std::cell::Ref<'_, FxHashMap<i32, FxHashSet<i32>>> {
        self.sent.borrow()
    }

    #[inline]
    pub(super) fn sent_borrow_mut(&self) -> std::cell::RefMut<'_, FxHashMap<i32, FxHashSet<i32>>> {
        self.sent.borrow_mut()
    }

    /// Drain pending forced exits of `pid` for which `owned(id)` is `true`; other entities'
    /// forced exits stay queued for the tracker that owns them (several trackers may share one view).
    #[inline]
    pub(super) fn take_force_exits_for(
        &mut self,
        pid: i32,
        out: &mut Vec<i32>,
        owned: impl Fn(i32) -> bool,
    ) {
        out.clear();
        if let Some(set) = self.force_exit.get_mut(&pid) {
            out.extend(set.iter().copied().filter(|&id| owned(id)));
            for id in out.iter() {
                set.remove(id);
            }
            out.sort_unstable();
            if set.is_empty() {
                self.force_exit.remove(&pid);
            }
        }
    }
}
