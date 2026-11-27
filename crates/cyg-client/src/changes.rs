//! Change tracking: what differs from what the consumer was last told.
//!
//! An SDK that keeps its own objects calls [`ClientState::track_changes`] once and
//! then applies the batch of [`ClientState::take_changes`], so its work follows the
//! size of an update instead of the size of the state.
//!
//! A batch is `[count u32]` followed by records, all integers little-endian:
//!
//! | record | operands |
//! |---|---|
//! | `GONE` | `[id i32]` |
//! | `NEW` | `[id i32][node u8: 1 entity, 2 map, 3 array]` |
//! | `ARRAY_LEN` | `[id i32][length u32]` |
//! | `FIELD` | `[id i32][name str][value]` |
//! | `MAP_ENTRY` | `[id i32][key str][value]` |
//! | `ARRAY_ENTRY` | `[id i32][index u32][value]` |
//! | `ROOT` | `[id i32]`, `0` for none |
//!
//! `str` is `[len u16][utf-8]`. A value is `[kind u8][data]`; kind `0` means the
//! field or entry is absent. A reference is only ever reported while its target
//! exists, and removals come first, then new nodes, then contents.

use std::collections::BTreeSet;
use std::mem::take;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::core::{ClientState, Collection, EntityValue, write_str};

pub const CHANGE_GONE: u8 = 1;
pub const CHANGE_NEW: u8 = 2;
pub const CHANGE_ARRAY_LEN: u8 = 3;
pub const CHANGE_FIELD: u8 = 4;
pub const CHANGE_MAP_ENTRY: u8 = 5;
pub const CHANGE_ARRAY_ENTRY: u8 = 6;
pub const CHANGE_ROOT: u8 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Entity = 1,
    Map = 2,
    Array = 3,
}

/// One place that holds a value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Slot {
    Field(i32, u8),
    Key(i32, String),
    Index(i32, u32),
}

#[derive(Default)]
pub(crate) struct Tracker {
    /// Nodes that may have appeared, vanished or changed kind.
    nodes: BTreeSet<i32>,
    /// Nodes the server removed, even if they were recreated since.
    removed: BTreeSet<i32>,
    slots: BTreeSet<Slot>,
    /// Arrays whose length may have changed.
    lengths: BTreeSet<i32>,
    root: bool,
    /// Nodes the consumer has been told about.
    known: FxHashMap<i32, NodeKind>,
    /// Target node -> slots referring to it, so they follow its existence.
    referrers: FxHashMap<i32, FxHashSet<Slot>>,
    /// Between [`ClientState::begin_resync`] and the end of the snapshot.
    resyncing: bool,
}

impl Tracker {
    pub fn node(&mut self, id: i32) {
        self.nodes.insert(id);
    }

    pub fn node_removed(&mut self, id: i32) {
        self.removed.insert(id);
        self.nodes.insert(id);
    }

    pub fn length(&mut self, id: i32) {
        self.lengths.insert(id);
    }

    pub fn root(&mut self) {
        self.root = true;
    }

    /// A slot changed from `old` to `new`.
    pub fn slot(&mut self, slot: Slot, old: Option<&EntityValue>, new: Option<&EntityValue>) {
        if let Some(EntityValue::Ref(target)) = old
            && let Some(slots) = self.referrers.get_mut(target)
        {
            slots.remove(&slot);
            if slots.is_empty() {
                self.referrers.remove(target);
            }
        }
        if let Some(EntityValue::Ref(target)) = new {
            self.referrers
                .entry(*target)
                .or_default()
                .insert(slot.clone());
        }
        self.slots.insert(slot);
    }

    /// Forget where a vanishing slot pointed, and report it.
    pub fn dropped(&mut self, slot: Slot, old: Option<&EntityValue>) {
        self.slot(slot, old, None);
    }

    pub fn resync_finished(&mut self) {
        self.resyncing = false;
    }
}

fn write_value(out: &mut Vec<u8>, value: Option<&EntityValue>) {
    match value {
        Some(value) => value.write(out),
        None => out.push(0),
    }
}

/// Records being assembled, with their count.
struct Batch {
    bytes: Vec<u8>,
    count: u32,
}

impl Batch {
    fn record(&mut self, kind: u8, id: i32) -> &mut Vec<u8> {
        self.count += 1;
        self.bytes.push(kind);
        self.bytes.extend_from_slice(&id.to_le_bytes());
        &mut self.bytes
    }
}

impl ClientState {
    /// Start recording changes. Everything already received counts as new.
    pub fn track_changes(&mut self) {
        if self.tracker.is_none() {
            self.tracker = Some(Box::default());
            self.mark_everything();
        }
    }

    /// Report every current node and slot in the next batch.
    pub(crate) fn mark_everything(&mut self) {
        let Some(tracker) = self.tracker.as_deref_mut() else {
            return;
        };
        for (&id, fields) in &self.entities {
            tracker.node(id);
            for (&field, value) in fields {
                tracker.slot(Slot::Field(id, field), None, Some(value));
            }
        }
        for (&id, collection) in &self.collections {
            tracker.node(id);
            match collection {
                Collection::Map(map) => {
                    for (key, value) in map {
                        tracker.slot(Slot::Key(id, key.clone()), None, Some(value));
                    }
                }
                Collection::Array(items) => {
                    tracker.length(id);
                    for (index, value) in items.iter().enumerate() {
                        tracker.slot(Slot::Index(id, index as u32), None, value.as_ref());
                    }
                }
            }
        }
        tracker.root();
    }

    /// Discard the state before receiving it again over a new connection. No
    /// changes are reported until the snapshot is complete, and then only the
    /// differences: nodes that still exist keep their identity.
    pub fn begin_resync(&mut self) {
        self.mark_everything();
        if let Some(tracker) = self.tracker.as_deref_mut() {
            tracker.referrers.clear();
            tracker.removed.clear();
            tracker.resyncing = true;
        }
        self.reset_state();
    }

    fn node_kind(&self, id: i32) -> Option<NodeKind> {
        if self.entities.contains_key(&id) {
            return Some(NodeKind::Entity);
        }
        Some(match self.collections.get(&id)? {
            Collection::Map(_) => NodeKind::Map,
            Collection::Array(_) => NodeKind::Array,
        })
    }

    /// The value as the consumer may see it: no references to missing nodes.
    fn visible<'a>(&self, value: Option<&'a EntityValue>) -> Option<&'a EntityValue> {
        value.filter(|v| match v {
            EntityValue::Ref(target) => self.node_kind(*target).is_some(),
            _ => true,
        })
    }

    /// The changes since the previous call, or `None` if there are none (or
    /// tracking is off, or a resync is still in progress).
    pub fn take_changes(&mut self) -> Option<Vec<u8>> {
        if self.tracker.as_deref().is_none_or(|t| t.resyncing) {
            return None;
        }
        let mut tracker = self.tracker.take()?;
        let batch = self.encode_changes(&mut tracker);
        self.tracker = Some(tracker);
        batch
    }

    fn encode_changes(&self, tracker: &mut Tracker) -> Option<Vec<u8>> {
        let mut batch = Batch {
            bytes: vec![0; 4],
            count: 0,
        };
        let removed = take(&mut tracker.removed);
        let nodes = take(&mut tracker.nodes);
        let mut appeared = Vec::new();
        let mut existence_changed = Vec::new();
        // All removals precede all new nodes.
        for &id in &nodes {
            let now = self.node_kind(id);
            if let Some(&was) = tracker.known.get(&id)
                && (now != Some(was) || removed.contains(&id))
            {
                tracker.known.remove(&id);
                batch.record(CHANGE_GONE, id);
                existence_changed.push(id);
            }
            if let Some(kind) = now
                && !tracker.known.contains_key(&id)
            {
                appeared.push((id, kind));
            }
        }
        for (id, kind) in appeared {
            tracker.known.insert(id, kind);
            batch.record(CHANGE_NEW, id).push(kind as u8);
            existence_changed.push(id);
            if kind == NodeKind::Array {
                tracker.lengths.insert(id);
            }
        }
        // References follow their target.
        for id in &existence_changed {
            if let Some(slots) = tracker.referrers.get(id) {
                tracker.slots.extend(slots.iter().cloned());
            }
        }

        for id in take(&mut tracker.lengths) {
            if let Some(Collection::Array(items)) = self.collections.get(&id)
                && tracker.known.contains_key(&id)
            {
                batch
                    .record(CHANGE_ARRAY_LEN, id)
                    .extend_from_slice(&(items.len() as u32).to_le_bytes());
            }
        }
        for slot in take(&mut tracker.slots) {
            self.encode_slot(tracker, slot, &mut batch);
        }
        let root_moved = self.root.is_some_and(|id| existence_changed.contains(&id));
        if take(&mut tracker.root) || root_moved {
            let root = self.root.filter(|&id| self.node_kind(id).is_some());
            batch.record(CHANGE_ROOT, root.unwrap_or(0));
        }

        if batch.count == 0 {
            return None;
        }
        batch.bytes[..4].copy_from_slice(&batch.count.to_le_bytes());
        Some(batch.bytes)
    }

    /// Slots of unknown nodes are skipped: their `GONE` record covers them.
    fn encode_slot(&self, tracker: &Tracker, slot: Slot, batch: &mut Batch) {
        let known = |id: i32, kind: NodeKind| tracker.known.get(&id) == Some(&kind);
        match slot {
            Slot::Field(id, field) => {
                // Without a name there is nothing to report; the schema's
                // arrival marks everything again.
                let Some(meta) = self.fields.get(&field) else {
                    return;
                };
                if known(id, NodeKind::Entity) {
                    let value = self.entities.get(&id).and_then(|e| e.get(&field));
                    let out = batch.record(CHANGE_FIELD, id);
                    write_str(out, &meta.name);
                    write_value(out, self.visible(value));
                }
            }
            Slot::Key(id, key) => {
                if known(id, NodeKind::Map)
                    && let Some(Collection::Map(map)) = self.collections.get(&id)
                {
                    let out = batch.record(CHANGE_MAP_ENTRY, id);
                    write_str(out, &key);
                    write_value(out, self.visible(map.get(&key)));
                }
            }
            Slot::Index(id, index) => {
                if known(id, NodeKind::Array)
                    && let Some(Collection::Array(items)) = self.collections.get(&id)
                    && let Some(item) = items.get(index as usize)
                {
                    let out = batch.record(CHANGE_ARRAY_ENTRY, id);
                    out.extend_from_slice(&index.to_le_bytes());
                    write_value(out, self.visible(item.as_ref()));
                }
            }
        }
    }
}
