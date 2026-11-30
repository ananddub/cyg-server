//! Type-driven single-owner private state: `Private<T>` field wrapper and `PrivateMap<T>`.

use cyg_wire::bytes::BufMut as _;
use super::tracker::EntityMapCore;
use super::{OP_REMOVE, OP_UPSERT, StateSync, SyncField, Syncable};
use crate::ctx::NetCtx;

/// Type-driven per-client private field (`Deref` + `DerefMut`).
///
/// Never included in public state broadcasts; dirty changes are sent in `O(1)` directly to `owner`
/// via `net.sync_to(owner.id(), ...)`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Private<T> {
    owner_id: i32,
    value: T,
}

impl<T: Default> Default for Private<T> {
    fn default() -> Self {
        Self {
            owner_id: 0,
            value: T::default(),
        }
    }
}

impl<T> Private<T> {
    #[inline]
    pub const fn new(owner: crate::Client, value: T) -> Self {
        Self {
            owner_id: owner.id(),
            value,
        }
    }

    #[inline]
    pub const fn for_id(owner_id: i32, value: T) -> Self {
        Self { owner_id, value }
    }

    #[inline]
    pub const fn owner(&self) -> crate::Client {
        crate::Client::new(self.owner_id)
    }

    #[inline]
    pub fn set_owner(&mut self, owner: crate::Client) {
        self.owner_id = owner.id();
    }
}

impl<T> std::ops::Deref for Private<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> std::ops::DerefMut for Private<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T: SyncField + Clone> SyncField for Private<T> {
    const KIND: u8 = T::KIND;
    const IS_PRIVATE: bool = true;

    #[inline]
    fn encode_value(&self, out: &mut Vec<u8>) {
        self.value.encode_value(out);
    }

    #[inline]
    fn field_eq(&self, other: &Self) -> bool {
        self.owner_id == other.owner_id && self.value.field_eq(&other.value)
    }

    #[inline]
    fn register_children() {
        T::register_children();
    }

    fn sync_private(
        &self,
        entity_id: i32,
        field_id: u8,
        reliable: bool,
        force: bool,
        prev: &mut Self,
        scratch: &mut Vec<u8>,
        net: &NetCtx,
    ) -> bool {
        if !force && self.field_eq(prev) {
            return false;
        }
        if self.owner_id != 0 {
            scratch.clear();
            scratch.push(OP_UPSERT);
            scratch.put_i32_le(entity_id);
            scratch.push(field_id);
            scratch.push(T::KIND);
            self.value.encode_value(scratch);
            T::encode_children_snapshot(&self.value, scratch);
            net.sync_to(self.owner_id, reliable, scratch);
        }
        prev.owner_id = self.owner_id;
        prev.value.clone_from(&self.value);
        true
    }

    fn snapshot_private(&self, entity_id: i32, field_id: u8, pid: i32, buf: &mut Vec<u8>) {
        if self.owner_id == pid && pid != 0 {
            buf.push(OP_UPSERT);
            buf.put_i32_le(entity_id);
            buf.push(field_id);
            buf.push(T::KIND);
            self.value.encode_value(buf);
            T::encode_children_snapshot(&self.value, buf);
        }
    }
}

/// Per-client private state map: each `Client` only receives their own `T` entry.
///
/// Zero filter callbacks, zero manual client lists — works directly with `#[derive(AutoSync)]`
/// and `self.sync_all(ctx)`.
#[derive(Debug, Clone, Default)]
pub struct PrivateMap<T: StateSync> {
    core: EntityMapCore<T>,
}

impl<T: StateSync> PrivateMap<T> {
    pub fn new() -> Self {
        Self {
            core: EntityMapCore::new(),
        }
    }

    pub fn insert(&mut self, client: crate::Client, initial: T) {
        self.core.insert(client.id(), initial);
    }

    pub fn remove(&mut self, client: crate::Client) -> Option<T> {
        self.core.remove(client.id())
    }

    #[inline]
    pub fn get(&self, client: crate::Client) -> Option<&T> {
        self.core.get(client.id())
    }

    #[inline]
    pub fn get_mut(&mut self, client: crate::Client) -> Option<&mut T> {
        self.core.get_mut(client.id())
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.core.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// Flush each client's private state changes directly to that client only (zero-alloc scratch reuse).
    pub fn flush(&mut self, net: &NetCtx) -> bool {
        let mut changed = false;
        let mut rel = std::mem::take(&mut self.core.rel_scratch);
        let mut unrel = std::mem::take(&mut self.core.unrel_scratch);
        let mut priv_buf = std::mem::take(&mut self.core.priv_scratch);

        for id in self.core.pending_removes.drain() {
            let mut rm = [0u8; 5];
            rm[0] = OP_REMOVE;
            rm[1..].copy_from_slice(&id.to_le_bytes());
            net.sync_to(id, true, &rm);
            changed = true;
        }

        let adds = std::mem::take(&mut self.core.pending_adds);
        for (&id, tracker) in &mut self.core.entries {
            rel.clear();
            unrel.clear();
            if adds.contains(&id) {
                tracker.state.snapshot_into(id, &mut rel);
                tracker.state.snapshot_private_into(id, id, &mut rel);
                tracker.prev.clone_from(&tracker.state);
            } else {
                changed |= tracker.state.flush_private(
                    id,
                    false,
                    &mut tracker.prev,
                    &mut priv_buf,
                    net,
                );
                tracker
                    .state
                    .diff_and_sync(id, &mut tracker.prev, &mut rel, &mut unrel);
            }
            if !rel.is_empty() {
                net.sync_to(id, true, &rel);
                changed = true;
            }
            if !unrel.is_empty() {
                net.sync_to(id, false, &unrel);
                changed = true;
            }
        }

        self.core.rel_scratch = rel;
        self.core.unrel_scratch = unrel;
        self.core.priv_scratch = priv_buf;
        changed
    }

    /// Send only `pid`'s own private state entry on join/reconnect.
    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        if let Some(tracker) = self.core.entries.get(&pid) {
            let mut snap = tracker.state.snapshot_for(pid);
            tracker.state.snapshot_private_into(pid, pid, &mut snap);
            if !snap.is_empty() {
                net.sync_to(pid, true, &snap);
            }
        }
    }
}

impl<T: StateSync> Syncable for PrivateMap<T> {
    #[inline]
    fn send_snapshot_to(&self, net: &NetCtx, pid: i32) {
        self.send_snapshot(net, pid);
    }

    #[inline]
    fn flush_to(&mut self, net: &NetCtx) -> bool {
        self.flush(net)
    }
}
