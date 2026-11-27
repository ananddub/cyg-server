//! Host-side copy of a room's synced state: entities, maps, arrays and per-player
//! views, encoded as the operation stream `cyg-client` decodes (see
//! `engine_webrtc_protocol::state`).
//!
//! - `value`: synced values and single-operation encoding
//! - `store`: the entities and collections themselves
//! - `views`: which player may see what
//! - `flush`: change tracking, frames and join snapshots

mod flush;
mod interest;
mod store;
mod value;
mod views;

use std::collections::BTreeMap;

use engine_webrtc_protocol::state::{op, tag};
use smol_str::SmolStr;

pub use value::EntityVal;
pub(crate) use value::stamp_state;

use flush::Journal;
use interest::{Interest, Seen};
use store::{Collection, Field, Store};
use value::{write_array_len, write_array_set, write_map_delete, write_map_set, write_op};
use views::Views;

/// Synced entity fields a room may hold.
pub const MAX_ENTITY_FIELDS: usize = 65_536;
/// Map entries plus array slots a room may hold.
pub const MAX_COLLECTION_ELEMENTS: usize = 65_536;
/// Longest synced map key in bytes.
pub const MAX_MAP_KEY: usize = 256;

#[derive(Default)]
pub struct SyncState {
    store: Store,
    views: Views,
    journal: Journal,
    root: Option<i32>,
    interest: Interest,
    /// Entities that came under interest management after everyone had them.
    withdrawn: Vec<(i32, bool)>,
}

/// The view node that stands for "near enough to receive `entity`". Guests'
/// node ids are not negative, so the two cannot clash.
fn interest_key(entity: i32) -> i32 {
    -1 - entity
}

impl SyncState {
    pub fn is_empty(&self) -> bool {
        self.store.entities.is_empty() && self.store.collections.is_empty()
    }

    pub fn set_field(&mut self, eid: i32, fid: u8, reliable: bool, view: bool, value: EntityVal) {
        if self.store.field_count >= MAX_ENTITY_FIELDS && !self.store.contains_field(eid, fid) {
            return;
        }
        let child = value.child();
        let (field, inserted) = self
            .store
            .entities
            .entry(eid)
            .or_default()
            .get_or_insert(fid, || Field {
                reliable,
                view,
                current: value.clone(),
                sent: None,
                dirty: false,
                sent_in: 0,
            });
        let was_reliable = field.reliable;
        field.reliable = reliable;
        field.view = view;
        field.current = value;
        // Rewriting the transmitted value needs no work at the next flush.
        if !field.dirty && field.sent.as_ref() != Some(&field.current) {
            field.dirty = true;
            self.journal.dirty.push((eid, fid));
        }
        if inserted {
            self.store.field_count += 1;
        }
        if !reliable && (inserted || was_reliable) {
            self.journal.unreliable.insert((eid, fid));
        } else if reliable && !inserted && !was_reliable {
            self.journal.unreliable.swap_remove(&(eid, fid));
        }
        if let Some(child) = child {
            let owner = if view {
                Some(eid)
            } else {
                self.views.guard_of(eid)
            };
            if let Some(owner) = owner {
                self.guard(child, owner);
            }
        }
    }

    /// Hide `node` and everything below it from players who cannot view `owner`.
    fn guard(&mut self, node: i32, owner: i32) {
        // An interest key limits by distance only: it never replaces a guard,
        // which would show private data to whoever is near.
        let by_distance = owner < 0;
        // Iterative: a guest controls how deep its references go.
        let mut pending = vec![node];
        while let Some(node) = pending.pop() {
            if node == owner || (by_distance && self.views.guard_of(node).is_some()) {
                continue;
            }
            // An unchanged guard also stops reference cycles.
            if self.views.set_guard(node, owner) {
                if by_distance {
                    self.store.public_children(node, &mut pending);
                } else {
                    self.store.children(node, &mut pending);
                }
            }
        }
    }

    /// Place an entity: from now on only players near it receive it. Entities that
    /// are private already stay governed by their view.
    pub fn interest_set(&mut self, entity: i32, x: f32, y: f32) {
        if entity < 0 || !interest::finite(&[x, y]) {
            return;
        }
        if !self.interest.positions.contains_key(&entity) {
            if self.views.guard_of(entity).is_some()
                || self.interest.positions.len() >= MAX_ENTITY_FIELDS
            {
                return;
            }
            let mut subtree = vec![entity];
            let key = interest_key(entity);
            let mut at = 0;
            while at < subtree.len() {
                let node = subtree[at];
                at += 1;
                let mut children = Vec::new();
                self.store.public_children(node, &mut children);
                for child in children {
                    if self.views.guard_of(child).is_none() && !subtree.contains(&child) {
                        subtree.push(child);
                    }
                }
            }
            // Whoever already has any of it must give it up first.
            for &node in &subtree {
                if self.store.entities.get(&node).is_some_and(|e| {
                    e.fields().any(|(_, f)| f.sent.is_some())
                }) {
                    self.withdrawn.push((node, false));
                } else if self.store.collections.contains_key(&node) {
                    self.withdrawn.push((node, true));
                }
            }
            self.guard(entity, key);
        }
        self.interest.set_position(entity, [x, y]);
    }

    /// Where a player looks from, and how far (`0`: the configured radius).
    pub fn interest_observe(&mut self, player: i32, x: f32, y: f32, radius: f32) {
        if interest::finite(&[x, y, radius]) {
            self.interest.observe(player, [x, y], radius);
        }
    }

    /// Bytes of unreliable entity updates per player and flush; `0` for no limit.
    pub fn interest_budget(&mut self, bytes: usize) {
        self.interest.budget = bytes;
    }

    /// The grid and radius used until a room says otherwise.
    pub fn configure_interest(&mut self, cell_size: f32, view_radius: f32) {
        self.interest = Interest::new(cell_size, view_radius);
    }

    /// Bring `player`'s view up to date with where everything is.
    pub(crate) fn update_interest(&mut self, player: i32) {
        let mut scratch = Vec::new();
        let (enter, leave) = self.interest.changes(player, &mut scratch);
        for entity in leave {
            if self.views.remove(player, interest_key(entity))
                && let Some(seen) = self.interest.visible.get_mut(&player)
            {
                seen.remove(&entity);
            }
        }
        let flush = self.journal.number();
        for entity in enter {
            if self.views.add(player, interest_key(entity)) {
                self.interest.visible.entry(player).or_default().insert(
                    entity,
                    // Revealing it sends everything it holds now.
                    Seen {
                        priority: 0.0,
                        sent_in: flush,
                    },
                );
            }
        }
    }

    /// A value placed into a guarded collection inherits the guard.
    fn guard_element(&mut self, collection: i32, child: Option<i32>) {
        if let (Some(child), Some(owner)) = (child, self.views.guard_of(collection)) {
            self.guard(child, owner);
        }
    }

    pub fn declare_map(&mut self, id: i32) {
        self.store
            .collections
            .entry(id)
            .or_insert_with(|| Collection::Map(BTreeMap::new()));
        self.journal
            .queue(id, |out| write_op(out, op::MAP_NEW, id));
    }

    pub fn map_set(&mut self, id: i32, key: String, value: EntityVal) {
        if key.len() > MAX_MAP_KEY {
            return;
        }
        let full = self.store.elements >= MAX_COLLECTION_ELEMENTS;
        let Collection::Map(map) = self
            .store
            .collections
            .entry(id)
            .or_insert_with(|| Collection::Map(BTreeMap::new()))
        else {
            return;
        };
        let key = SmolStr::from(key);
        if !map.contains_key(&key) {
            if full {
                return;
            }
            self.store.elements += 1;
        }
        self.journal
            .queue(id, |out| write_map_set(out, id, &key, &value));
        let child = value.child();
        map.insert(key, value);
        self.guard_element(id, child);
    }

    pub fn map_remove(&mut self, id: i32, key: &str) {
        let Some(Collection::Map(map)) = self.store.collections.get_mut(&id) else {
            return;
        };
        if map.remove(key).is_some() {
            self.store.elements -= 1;
            self.journal
                .queue(id, |out| write_map_delete(out, id, key));
        }
    }

    pub fn array_set(&mut self, id: i32, index: u32, value: EntityVal) {
        let slot = index as usize;
        let elements = self.store.elements;
        let Collection::Array(items) = self
            .store
            .collections
            .entry(id)
            .or_insert_with(|| Collection::Array(Vec::new()))
        else {
            return;
        };
        if slot >= items.len() {
            let grow = (slot - items.len()).saturating_add(1);
            if elements.saturating_add(grow) > MAX_COLLECTION_ELEMENTS {
                return;
            }
            items.resize(slot + 1, EntityVal::I32(0));
            self.store.elements += grow;
        }
        self.journal
            .queue(id, |out| write_array_set(out, id, index, &value));
        let child = value.child();
        items[slot] = value;
        self.guard_element(id, child);
    }

    pub fn array_truncate(&mut self, id: i32, len: u32) {
        let Collection::Array(items) = self
            .store
            .collections
            .entry(id)
            .or_insert_with(|| Collection::Array(Vec::new()))
        else {
            return;
        };
        let removed = items.len().saturating_sub(len as usize);
        items.truncate(len as usize);
        let len = items.len() as u32;
        self.store.elements -= removed;
        self.journal
            .queue(id, |out| write_array_len(out, id, len));
    }

    pub fn set_root(&mut self, id: i32) {
        self.root = Some(id);
        self.journal.root_pending = true;
    }

    /// Forget an entity or collection. Returns the removal frame to send now and
    /// the players that may see it (`None` for everyone).
    pub(crate) fn remove(&mut self, id: i32) -> (Vec<u8>, Option<Vec<i32>>) {
        let audience = self.views.guard_of(id).map(|owner| {
            let mut players = self.views.viewers(owner).to_vec();
            players.sort_unstable();
            players
        });
        if let Some(entity) = self.store.entities.remove(&id) {
            for (fid, field) in entity.fields() {
                self.store.field_count -= 1;
                if !field.reliable {
                    self.journal.unreliable.swap_remove(&(id, fid));
                }
            }
        }
        if let Some(collection) = self.store.collections.remove(&id) {
            self.store.elements -= collection.len();
        }
        self.journal.drop_queued(id);
        self.views.forget_node(id);
        if id >= 0 {
            self.views.forget_node(interest_key(id));
            self.interest.forget_entity(id);
        }
        let mut frame = vec![tag::STATE];
        write_op(&mut frame, op::REMOVE, id);
        (frame, audience)
    }

    pub fn view_add(&mut self, player: i32, node: i32) {
        self.views.add(player, node);
    }

    pub fn view_remove(&mut self, player: i32, node: i32) {
        self.views.remove(player, node);
    }

    pub fn view_has(&self, player: i32, node: i32) -> bool {
        self.views.sees(player, node)
    }

    pub fn forget_player(&mut self, player: i32) {
        self.views.forget_player(player);
        self.interest.forget_player(player);
    }
}
