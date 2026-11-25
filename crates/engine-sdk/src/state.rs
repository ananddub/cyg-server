//! Colyseus-style inline `define_state!` macro with reliable/unreliable auto-diff & snapshots.

use std::collections::BTreeMap;

use crate::ctx::NetCtx;

pub const OP_UPSERT: u8 = 1;
pub const OP_REMOVE: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SplitPatch {
    pub reliable: Option<Vec<u8>>,
    pub unreliable: Option<Vec<u8>>,
}

impl SplitPatch {
    pub fn is_empty(&self) -> bool {
        self.reliable.is_none() && self.unreliable.is_none()
    }
}

/// Trait implemented automatically by [`define_state!`] for dirty-field auto-diff and snapshots.
pub trait StateSync: Clone + Default + PartialEq + 'static {
    fn descriptor() -> &'static [(&'static str, bool)];
    fn diff_split(&self, prev: &Self) -> SplitPatch;
    fn snapshot(&self) -> Vec<u8>;
}

/// Tracks previous tick state and flushes reliable patches before unreliable patches (Colyseus order).
#[derive(Debug, Clone, Default)]
pub struct StateTracker<T: StateSync> {
    pub state: T,
    prev: T,
}

impl<T: StateSync> StateTracker<T> {
    pub fn new(initial: T) -> Self {
        Self {
            prev: initial.clone(),
            state: initial,
        }
    }

    /// Compute reliable/unreliable delta against the last flushed snapshot and advance `prev`.
    pub fn take_split(&mut self) -> SplitPatch {
        let patch = self.state.diff_split(&self.prev);
        if !patch.is_empty() {
            self.prev = self.state.clone();
        }
        patch
    }

    /// Flush reliable changes first, then unreliable changes, to the room.
    pub fn flush(&mut self, net: &NetCtx) -> bool {
        let patch = self.take_split();
        let changed = !patch.is_empty();
        if let Some(rel) = patch.reliable {
            net.sync_reliable(&rel);
        }
        if let Some(unrel) = patch.unreliable {
            net.sync(&unrel);
        }
        changed
    }

    /// Send a full reliable snapshot to a newly joined player.
    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        net.sync_to(pid, true, &self.state.snapshot());
    }
}

fn push_upsert(buf: &mut Vec<u8>, id: i32, fields: &[u8]) {
    buf.push(OP_UPSERT);
    buf.extend_from_slice(&id.to_le_bytes());
    let len = fields.len().min(u16::MAX as usize) as u16;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&fields[..len as usize]);
}

/// Colyseus-style entity/player map tracker: emits reliable `Add`/`Remove`/reliable fields
/// before unreliable field updates (e.g. `x, y, z`).
#[derive(Debug, Clone)]
pub struct MapTracker<T: StateSync> {
    entries: BTreeMap<i32, StateTracker<T>>,
    pending_adds: Vec<i32>,
    pending_removes: Vec<i32>,
}

impl<T: StateSync> Default for MapTracker<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: StateSync> MapTracker<T> {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            pending_adds: Vec::new(),
            pending_removes: Vec::new(),
        }
    }

    pub fn insert(&mut self, id: i32, initial: T) {
        self.pending_removes.retain(|&r| r != id);
        if !self.pending_adds.contains(&id) {
            self.pending_adds.push(id);
        }
        self.entries.insert(id, StateTracker::new(initial));
    }

    pub fn remove(&mut self, id: i32) -> Option<T> {
        let removed = self.entries.remove(&id).map(|t| t.state);
        if removed.is_some() {
            self.pending_adds.retain(|&a| a != id);
            if !self.pending_removes.contains(&id) {
                self.pending_removes.push(id);
            }
        }
        removed
    }

    pub fn get(&self, id: i32) -> Option<&T> {
        self.entries.get(&id).map(|t| &t.state)
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut T> {
        self.entries.get_mut(&id).map(|t| &mut t.state)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Collect all pending removes, adds, and per-entity field deltas split by reliability.
    pub fn take_split(&mut self) -> SplitPatch {
        let mut rel = Vec::new();
        let mut unrel = Vec::new();

        for id in self.pending_removes.drain(..) {
            rel.push(OP_REMOVE);
            rel.extend_from_slice(&id.to_le_bytes());
        }

        let adds = std::mem::take(&mut self.pending_adds);
        for (&id, tracker) in &mut self.entries {
            if adds.contains(&id) {
                let snap = tracker.state.snapshot();
                if !snap.is_empty() {
                    push_upsert(&mut rel, id, &snap);
                }
                tracker.prev = tracker.state.clone();
            } else {
                let patch = tracker.take_split();
                if let Some(r) = patch.reliable {
                    push_upsert(&mut rel, id, &r);
                }
                if let Some(u) = patch.unreliable {
                    push_upsert(&mut unrel, id, &u);
                }
            }
        }

        SplitPatch {
            reliable: (!rel.is_empty()).then_some(rel),
            unreliable: (!unrel.is_empty()).then_some(unrel),
        }
    }

    /// Flush reliable `Remove`/`Add`/reliable fields first, then unreliable field updates.
    pub fn flush(&mut self, net: &NetCtx) -> bool {
        let patch = self.take_split();
        let changed = !patch.is_empty();
        if let Some(rel) = patch.reliable {
            net.sync_reliable(&rel);
        }
        if let Some(unrel) = patch.unreliable {
            net.sync(&unrel);
        }
        changed
    }

    /// Encode a full snapshot of all current entities for a newly joined player.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut buf = Vec::new();
        for (&id, tracker) in &self.entries {
            let snap = tracker.state.snapshot();
            if !snap.is_empty() {
                push_upsert(&mut buf, id, &snap);
            }
        }
        buf
    }

    pub fn send_snapshot(&self, net: &NetCtx, pid: i32) {
        let snap = self.snapshot();
        if !snap.is_empty() {
            net.sync_to(pid, true, &snap);
        }
    }
}

/// Encode a single `(field_idx, postcard_bytes)` entry into `buf`.
pub fn push_field<V: serde::Serialize>(buf: &mut Vec<u8>, idx: u8, val: &V) {
    if let Ok(encoded) = postcard::to_allocvec(val) {
        buf.push(idx);
        let len = encoded.len().min(u16::MAX as usize) as u16;
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(&encoded[..len as usize]);
    }
}

/// Define a room/entity state struct with per-field `reliable` / `unreliable` delta tracking.
#[macro_export]
macro_rules! define_state {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $(pub $field:ident : $ty:ty => $mode:ident),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Default, $crate::Serialize, $crate::Deserialize)]
        pub struct $name {
            $(pub $field: $ty),*
        }

        impl $crate::StateSync for $name {
            fn descriptor() -> &'static [(&'static str, bool)] {
                &[
                    $((stringify!($field), $crate::__is_reliable_mode!($mode))),*
                ]
            }

            fn diff_split(&self, prev: &Self) -> $crate::SplitPatch {
                let mut rel = Vec::new();
                let mut unrel = Vec::new();
                let mut idx: u8 = 0;
                $(
                    if self.$field != prev.$field {
                        if $crate::__is_reliable_mode!($mode) {
                            $crate::state::push_field(&mut rel, idx, &self.$field);
                        } else {
                            $crate::state::push_field(&mut unrel, idx, &self.$field);
                        }
                    }
                    idx = idx.wrapping_add(1);
                )*
                let _ = idx;
                $crate::SplitPatch {
                    reliable: (!rel.is_empty()).then_some(rel),
                    unreliable: (!unrel.is_empty()).then_some(unrel),
                }
            }

            fn snapshot(&self) -> Vec<u8> {
                let mut buf = Vec::new();
                let mut idx: u8 = 0;
                $(
                    $crate::state::push_field(&mut buf, idx, &self.$field);
                    idx = idx.wrapping_add(1);
                )*
                let _ = idx;
                buf
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __is_reliable_mode {
    (reliable) => {
        true
    };
    (unreliable) => {
        false
    };
}
