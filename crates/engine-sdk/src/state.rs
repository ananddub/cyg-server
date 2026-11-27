//! Colyseus-style inline `define_state!` macro with reliable/unreliable auto-diff & snapshots.
//!
//! The wire format is the one `cyg-client` decodes: a stream of
//! `[OP_UPSERT][entity i32][field u8][kind u8][value]` and `[OP_REMOVE][entity i32]`.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use engine_webrtc_protocol::state::{kind, op};

use crate::ctx::NetCtx;

pub const OP_UPSERT: u8 = op::UPSERT;
pub const OP_REMOVE: u8 = op::REMOVE;

pub const KIND_I32: u8 = kind::I32;
pub const KIND_F32: u8 = kind::F32;
pub const KIND_BOOL: u8 = kind::BOOL;
pub const KIND_STR: u8 = kind::STR;

/// A value type that can be replicated to clients.
pub trait SyncField {
    const KIND: u8;
    fn encode_value(&self, out: &mut Vec<u8>);
}

macro_rules! int_sync_field {
    ($($ty:ty),*) => {$(
        impl SyncField for $ty {
            const KIND: u8 = KIND_I32;
            fn encode_value(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&i32::from(*self).to_le_bytes());
            }
        }
    )*};
}
int_sync_field!(i8, u8, i16, u16, i32);

impl SyncField for u32 {
    const KIND: u8 = KIND_I32;
    /// Sent as the same 32 bits; read it back with `as u32`.
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl SyncField for f32 {
    const KIND: u8 = KIND_F32;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
}

impl SyncField for bool {
    const KIND: u8 = KIND_BOOL;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
}

impl SyncField for String {
    const KIND: u8 = KIND_STR;
    fn encode_value(&self, out: &mut Vec<u8>) {
        let mut len = self.len().min(u16::MAX as usize);
        while !self.is_char_boundary(len) {
            len -= 1;
        }
        out.extend_from_slice(&(len as u16).to_le_bytes());
        out.extend_from_slice(&self.as_bytes()[..len]);
    }
}

/// Field ids shared by every state type of the room: one id per `(name, kind)`.
static FIELD_REGISTRY: Mutex<Vec<(&'static str, u8)>> = Mutex::new(Vec::new());

/// Wire id of a field, assigning (and announcing to the host) new ones.
pub fn field_id(name: &'static str, kind: u8) -> u8 {
    let mut fields = FIELD_REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(id) = fields.iter().position(|&f| f == (name, kind)) {
        return id as u8;
    }
    assert!(fields.len() < 256, "more than 256 distinct synced fields");
    fields.push((name, kind));
    let descriptor = describe(&fields);
    crate::abi::register_schema(&descriptor);
    (fields.len() - 1) as u8
}

/// The schema descriptor sent to clients: `id:kind:name,...`.
pub fn schema_descriptor() -> String {
    describe(
        &FIELD_REGISTRY
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    )
}

fn describe(fields: &[(&'static str, u8)]) -> String {
    fields
        .iter()
        .enumerate()
        .map(|(id, (name, kind))| format!("{id}:{kind}:{name}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Append one field upsert operation.
pub fn push_field<V: SyncField>(buf: &mut Vec<u8>, entity_id: i32, name: &'static str, val: &V) {
    let id = field_id(name, V::KIND);
    buf.push(OP_UPSERT);
    buf.extend_from_slice(&entity_id.to_le_bytes());
    buf.push(id);
    buf.push(V::KIND);
    val.encode_value(buf);
}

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
    /// Announce every field to the host so clients can resolve names.
    fn register();
    /// Changed fields of entity `entity_id`.
    fn diff_for(&self, entity_id: i32, prev: &Self) -> SplitPatch;
    /// All fields of entity `entity_id`.
    fn snapshot_for(&self, entity_id: i32) -> Vec<u8>;

    fn diff_split(&self, prev: &Self) -> SplitPatch {
        self.diff_for(0, prev)
    }

    fn snapshot(&self) -> Vec<u8> {
        self.snapshot_for(0)
    }
}

/// Tracks previous tick state and flushes reliable patches before unreliable patches (Colyseus order).
#[derive(Debug, Clone, Default)]
pub struct StateTracker<T: StateSync> {
    pub state: T,
    prev: T,
    entity_id: i32,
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
        }
    }

    /// Compute reliable/unreliable delta against the last flushed snapshot and advance `prev`.
    pub fn take_split(&mut self) -> SplitPatch {
        let patch = self.state.diff_for(self.entity_id, &self.prev);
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
        net.sync_to(pid, true, &self.state.snapshot_for(self.entity_id));
    }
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
        T::register();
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
        self.entries.insert(id, StateTracker::for_entity(id, initial));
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
                rel.extend(tracker.state.snapshot_for(id));
                tracker.prev = tracker.state.clone();
            } else {
                let patch = tracker.take_split();
                if let Some(r) = patch.reliable {
                    rel.extend(r);
                }
                if let Some(u) = patch.unreliable {
                    unrel.extend(u);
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
            buf.extend(tracker.state.snapshot_for(id));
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

            fn register() {
                $(
                    $crate::state::field_id(
                        stringify!($field),
                        <$ty as $crate::state::SyncField>::KIND,
                    );
                )*
            }

            fn diff_for(&self, entity_id: i32, prev: &Self) -> $crate::SplitPatch {
                let mut rel = Vec::new();
                let mut unrel = Vec::new();
                $(
                    if self.$field != prev.$field {
                        let dst = if $crate::__is_reliable_mode!($mode) {
                            &mut rel
                        } else {
                            &mut unrel
                        };
                        $crate::state::push_field(dst, entity_id, stringify!($field), &self.$field);
                    }
                )*
                $crate::SplitPatch {
                    reliable: (!rel.is_empty()).then_some(rel),
                    unreliable: (!unrel.is_empty()).then_some(unrel),
                }
            }

            fn snapshot_for(&self, entity_id: i32) -> Vec<u8> {
                let mut buf = Vec::new();
                $(
                    $crate::state::push_field(&mut buf, entity_id, stringify!($field), &self.$field);
                )*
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
