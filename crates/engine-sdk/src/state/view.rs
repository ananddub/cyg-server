//! Per-client entity visibility filter (`StateView`) for `#[sync(view)]` / `#[sync(view = tag)]`.

use rustc_hash::FxHashMap;

/// Per-client entity visibility filter (Colyseus `StateView` parity for `#[sync(view)]` /
/// `#[sync(view = tag)]` fields). Supports up to 64 distinct view tags (`0..64`).
#[derive(Debug, Clone, Default)]
pub struct StateView {
    grants: FxHashMap<i32, FxHashMap<i32, u64>>,
}

impl StateView {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Grant `client` visibility to `#[sync(view)]` (tag `0`) fields of `entity_id`.
    #[inline]
    pub fn allow(&mut self, client: crate::Client, entity_id: i32) {
        self.allow_tag(client, entity_id, 0);
    }

    /// Grant `client` visibility to `#[sync(view = tag)]` fields of `entity_id` (`tag < 64`).
    #[inline]
    pub fn allow_tag(&mut self, client: crate::Client, entity_id: i32, tag: u8) {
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
    pub fn revoke(&mut self, client: crate::Client, entity_id: i32) {
        if let Some(entities) = self.grants.get_mut(&client.id()) {
            entities.remove(&entity_id);
        }
    }

    /// Revoke a specific `tag` (`0..64`) of `entity_id` from `client`.
    #[inline]
    pub fn revoke_tag(&mut self, client: crate::Client, entity_id: i32, tag: u8) {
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

    /// Remove all visibility grants for a disconnected `client`.
    #[inline]
    pub fn remove_client(&mut self, client: crate::Client) {
        self.grants.remove(&client.id());
    }

    /// Returns `true` if `client` has any view grant for `entity_id`.
    #[inline]
    pub fn has(&self, client: crate::Client, entity_id: i32) -> bool {
        self.mask_for(client.id(), entity_id) != 0
    }

    /// Returns `true` if `client` has `tag` visibility for `entity_id`.
    #[inline]
    pub fn has_tag(&self, client: crate::Client, entity_id: i32, tag: u8) -> bool {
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
}
