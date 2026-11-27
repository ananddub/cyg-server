//! Turning changes into frames. The cost of a flush follows what changed, not how
//! large the state is.

use std::collections::BTreeMap;

use engine_webrtc_protocol::state::{op, tag};
use indexmap::IndexSet;
use rustc_hash::{FxBuildHasher, FxHashMap};

use super::SyncState;
use super::interest::Seen;
use super::store::Field;
use super::value::{write_field, write_field_clear, write_op};
use super::views::{Requirements, Views};

/// Flushes within which every unchanged unreliable field is sent again.
const UNRELIABLE_REFRESH_FLUSHES: usize = 60;
/// Largest state frame; bigger states are split on operation boundaries.
const FRAME_BYTES: usize = 48 * 1024;

/// A state frame to send; `player` is `None` for the whole room.
pub(crate) struct StateFrame {
    pub player: Option<i32>,
    pub reliable: bool,
    pub data: Vec<u8>,
}

/// State operations packed into as few frames as the size limit allows.
#[derive(Default)]
struct Frames(Vec<Vec<u8>>);

impl Frames {
    fn push(&mut self, operation: &[u8]) {
        match self.0.last_mut() {
            Some(frame) if frame.len() + operation.len() <= FRAME_BYTES => {
                frame.extend_from_slice(operation);
            }
            _ => {
                let mut frame = Vec::with_capacity(1 + operation.len());
                frame.push(tag::STATE);
                frame.extend_from_slice(operation);
                self.0.push(frame);
            }
        }
    }
}

/// Frames of one flush, by audience.
#[derive(Default)]
struct Outgoing {
    reliable: Frames,
    unreliable: Frames,
    /// By `(player, reliable)`.
    private: BTreeMap<(i32, bool), Frames>,
}

impl Outgoing {
    fn private(&mut self, player: i32, reliable: bool) -> &mut Frames {
        self.private.entry((player, reliable)).or_default()
    }

    fn into_frames(self) -> Vec<StateFrame> {
        let public = [(None, true, self.reliable), (None, false, self.unreliable)];
        let private = self
            .private
            .into_iter()
            .map(|((player, reliable), frames)| (Some(player), reliable, frames));
        public
            .into_iter()
            .chain(private)
            .flat_map(|(player, reliable, frames)| {
                frames.0.into_iter().map(move |data| StateFrame {
                    player,
                    reliable,
                    data,
                })
            })
            .collect()
    }
}

/// One queued collection operation inside [`Journal::bytes`].
struct Queued {
    collection: i32,
    start: usize,
    end: usize,
}

/// What happened since the last flush. Its buffers are reused between flushes.
#[derive(Default)]
pub(super) struct Journal {
    /// Number of the current flush.
    number: u32,
    /// Fields written since the last flush.
    pub dirty: Vec<(i32, u8)>,
    /// Every unreliable field, visited in turn to repeat lost values.
    pub unreliable: IndexSet<(i32, u8), FxBuildHasher>,
    cursor: usize,
    /// Accumulates `unreliable.len()` per flush; each full period buys one visit.
    refresh_credit: usize,
    /// Encoded collection operations, back to back.
    bytes: Vec<u8>,
    queued: Vec<Queued>,
    /// Collection -> queued operations before this index died with it.
    dropped: FxHashMap<i32, usize>,
    pub root_pending: bool,
    /// Space for encoding one operation.
    scratch: Vec<u8>,
}

impl Journal {
    /// The number of the latest flush.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// Queue one collection operation, written by `encode`.
    pub fn queue(&mut self, collection: i32, encode: impl FnOnce(&mut Vec<u8>)) {
        let start = self.bytes.len();
        encode(&mut self.bytes);
        self.queued.push(Queued {
            collection,
            start,
            end: self.bytes.len(),
        });
    }

    /// Discard what is queued for a removed collection.
    pub fn drop_queued(&mut self, collection: i32) {
        if !self.queued.is_empty() {
            self.dropped.insert(collection, self.queued.len());
        }
    }

    fn next_unreliable(&mut self) -> Option<(i32, u8)> {
        if self.cursor >= self.unreliable.len() {
            self.cursor = 0;
        }
        let key = self.unreliable.get_index(self.cursor).copied();
        self.cursor += 1;
        key
    }
}

/// Add a field update to the frames of everyone allowed to receive it.
fn route_field(
    views: &Views,
    out: &mut Outgoing,
    scratch: &mut Vec<u8>,
    (entity, id): (i32, u8),
    field: &Field,
) {
    scratch.clear();
    write_field(scratch, entity, id, &field.current);
    let required = requirements(views, entity, field);
    let Some(first) = required.iter().flatten().next() else {
        if field.reliable {
            out.reliable.push(scratch);
        } else {
            out.unreliable.push(scratch);
        }
        return;
    };
    for &player in views.viewers(*first) {
        if views.allows(player, required) {
            out.private(player, field.reliable).push(scratch);
        }
    }
}

/// The view nodes required to receive a field.
fn requirements(views: &Views, entity: i32, field: &Field) -> Requirements {
    [views.guard_of(entity), field.view.then_some(entity)]
}

impl SyncState {
    /// Everything that changed since the previous flush.
    pub(crate) fn flush(&mut self) -> Vec<StateFrame> {
        let mut out = Outgoing::default();
        let mut scratch = std::mem::take(&mut self.journal.scratch);
        self.journal.number = self.journal.number.wrapping_add(1);

        for (node, collection) in std::mem::take(&mut self.withdrawn) {
            scratch.clear();
            let code = if collection {
                op::COLLECTION_DROP
            } else {
                op::REMOVE
            };
            write_op(&mut scratch, code, node);
            out.reliable.push(&scratch);
        }
        let observers: Vec<i32> = self.interest.observers.keys().copied().collect();
        for player in observers {
            self.update_interest(player);
        }

        if std::mem::take(&mut self.journal.root_pending)
            && let Some(root) = self.root
        {
            scratch.clear();
            write_op(&mut scratch, op::ROOT, root);
            out.reliable.push(&scratch);
        }
        self.flush_changed_fields(&mut out, &mut scratch);
        self.flush_refreshed_fields(&mut out, &mut scratch);
        self.flush_prioritized(&mut out, &mut scratch);
        self.flush_collections(&mut out);
        self.flush_view_changes(&mut out, &mut scratch);

        self.journal.scratch = scratch;
        out.into_frames()
    }

    fn flush_changed_fields(&mut self, out: &mut Outgoing, scratch: &mut Vec<u8>) {
        let number = self.journal.number;
        for key in self.journal.dirty.drain(..) {
            // The entity may have been removed since the write.
            let Some(field) = self.store.field_mut(key.0, key.1) else {
                continue;
            };
            if !std::mem::take(&mut field.dirty) || field.sent.as_ref() == Some(&field.current) {
                continue;
            }
            field.sent = Some(field.current.clone());
            field.sent_in = number;
            // Under a budget, positioned entities' unreliable updates take turns.
            if !field.reliable
                && self.interest.budget > 0
                && self.interest.positions.contains_key(&key.0)
            {
                self.interest.changed.insert(key.0, number);
                continue;
            }
            route_field(&self.views, out, scratch, key, field);
        }
    }

    /// Give each player the most urgent waiting updates that fit the budget. An
    /// update left out gains urgency, so none waits forever.
    fn flush_prioritized(&mut self, out: &mut Outgoing, scratch: &mut Vec<u8>) {
        if self.interest.budget == 0 {
            return;
        }
        let number = self.journal.number;
        let mut visible = std::mem::take(&mut self.interest.visible);
        let mut update = Vec::new();
        for (&player, seen) in &mut visible {
            let mut waiting = Vec::new();
            for (&entity, state) in seen.iter_mut() {
                let changed = self.interest.changed.get(&entity);
                if changed.is_some_and(|&at| at > state.sent_in) {
                    state.priority += self.interest.weight(player, entity);
                    waiting.push((state.priority, entity));
                }
            }
            waiting.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut used = 0;
            for (_, entity) in waiting {
                let Some(held) = self.store.entities.get(&entity) else {
                    continue;
                };
                let Some(last) = seen.get(&entity).map(|s| s.sent_in) else {
                    continue;
                };
                update.clear();
                for (id, field) in held.fields() {
                    let required = requirements(&self.views, entity, field);
                    // Only what changed since this player last heard of it.
                    if !field.reliable
                        && field.sent_in > last
                        && self.views.allows(player, required)
                    {
                        scratch.clear();
                        write_field(scratch, entity, id, &field.current);
                        update.extend_from_slice(scratch);
                    }
                }
                // At least one, however small the budget.
                if used > 0 && used + update.len() > self.interest.budget {
                    break;
                }
                used += update.len();
                if !update.is_empty() {
                    out.private(player, false).push(&update);
                }
                if let Some(state) = seen.get_mut(&entity) {
                    *state = Seen {
                        priority: 0.0,
                        sent_in: number,
                    };
                }
            }
        }
        self.interest.visible = visible;
    }

    /// Unreliable updates can be lost, so a rotating share of the unreliable
    /// fields is sent again each flush until every client has converged.
    fn flush_refreshed_fields(&mut self, out: &mut Outgoing, scratch: &mut Vec<u8>) {
        let number = self.journal.number;
        self.journal.refresh_credit += self.journal.unreliable.len();
        while self.journal.refresh_credit >= UNRELIABLE_REFRESH_FLUSHES {
            self.journal.refresh_credit -= UNRELIABLE_REFRESH_FLUSHES;
            let Some(key) = self.journal.next_unreliable() else {
                break;
            };
            if let Some(field) = self.store.field_mut(key.0, key.1)
                && field.sent_in != number
            {
                field.sent_in = number;
                route_field(&self.views, out, scratch, key, field);
            }
        }
    }

    fn flush_collections(&mut self, out: &mut Outgoing) {
        let journal = &mut self.journal;
        for (index, queued) in journal.queued.iter().enumerate() {
            if journal
                .dropped
                .get(&queued.collection)
                .is_some_and(|&end| index < end)
            {
                continue;
            }
            let operation = &journal.bytes[queued.start..queued.end];
            match self.views.guard_of(queued.collection) {
                None => out.reliable.push(operation),
                Some(owner) => {
                    for &player in self.views.viewers(owner) {
                        out.private(player, true).push(operation);
                    }
                }
            }
        }
        journal.queued.clear();
        journal.bytes.clear();
        journal.dropped.clear();
    }

    fn flush_view_changes(&mut self, out: &mut Outgoing, scratch: &mut Vec<u8>) {
        let mut changes = std::mem::take(&mut self.views.changes);
        for change in changes.drain(..) {
            // Skip changes that a later one in this batch undid.
            if self.views.sees(change.player, change.node) != change.added {
                continue;
            }
            let frames = out.private(change.player, true);
            self.view_operations(change.player, change.node, change.added, frames, scratch);
        }
        self.views.changes = changes;
    }

    /// Operations revealing or hiding everything that depends on `node`.
    fn view_operations(
        &self,
        player: i32,
        node: i32,
        added: bool,
        out: &mut Frames,
        scratch: &mut Vec<u8>,
    ) {
        // When hiding, an item was visible if its other requirements hold.
        let affected = |required: Requirements| {
            required.contains(&Some(node))
                && required
                    .iter()
                    .flatten()
                    .all(|&n| (!added && n == node) || self.views.sees(player, n))
        };
        // Only the node's own view fields and what it guards can depend on it.
        let mut dependents: Vec<i32> = self.views.guarded_by(node).chain([node]).collect();
        dependents.sort_unstable();
        dependents.dedup();

        for &id in &dependents {
            let Some(entity) = self.store.entities.get(&id) else {
                continue;
            };
            for (field_id, field) in entity.fields() {
                let required = requirements(&self.views, id, field);
                if !affected(required) {
                    continue;
                }
                scratch.clear();
                if added {
                    write_field(scratch, id, field_id, &field.current);
                } else if required[0] == Some(node) {
                    // The whole entity goes; one removal covers its fields.
                    write_op(scratch, op::REMOVE, id);
                    out.push(scratch);
                    break;
                } else {
                    write_field_clear(scratch, id, field_id);
                }
                out.push(scratch);
            }
        }
        for &id in &dependents {
            let Some(collection) = self.store.collections.get(&id) else {
                continue;
            };
            if !affected([self.views.guard_of(id), None]) {
                continue;
            }
            if added {
                collection.operations(id, scratch, |operation| out.push(operation));
            } else {
                scratch.clear();
                write_op(scratch, op::COLLECTION_DROP, id);
                out.push(scratch);
            }
        }
    }

    /// Frames reproducing the state `player` may see.
    pub(crate) fn snapshot(&self, player: i32) -> Vec<Vec<u8>> {
        let mut frames = Frames::default();
        let mut scratch = Vec::new();
        if let Some(root) = self.root {
            write_op(&mut scratch, op::ROOT, root);
            frames.push(&scratch);
        }
        let mut entities: Vec<_> = self.store.entities.iter().collect();
        entities.sort_unstable_by_key(|(id, _)| **id);
        for (&id, entity) in entities {
            for (field_id, field) in entity.fields() {
                if self.views.allows(player, requirements(&self.views, id, field)) {
                    scratch.clear();
                    write_field(&mut scratch, id, field_id, &field.current);
                    frames.push(&scratch);
                }
            }
        }
        let mut collections: Vec<_> = self.store.collections.iter().collect();
        collections.sort_unstable_by_key(|(id, _)| **id);
        for (&id, collection) in collections {
            if self.views.allows(player, [self.views.guard_of(id), None]) {
                collection.operations(id, &mut scratch, |operation| frames.push(operation));
            }
        }
        frames.0
    }
}
