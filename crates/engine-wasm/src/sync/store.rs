//! The authoritative copy of a room's entities, maps and arrays.

use std::collections::BTreeMap;

use engine_webrtc_protocol::state::op;
use rustc_hash::FxHashMap;
use smol_str::SmolStr;

use super::value::{EntityVal, write_array_len, write_array_set, write_map_set, write_op};

#[derive(Debug)]
pub(super) struct Field {
    pub reliable: bool,
    /// Only players whose view contains the entity receive it.
    pub view: bool,
    pub current: EntityVal,
    /// Value of the last transmission.
    pub sent: Option<EntityVal>,
    /// Already listed for the next flush.
    pub dirty: bool,
    /// Number of the flush that last sent this field.
    pub sent_in: u32,
}

/// Fields of one entity, ordered by field id.
#[derive(Debug, Default)]
pub(super) struct Entity(Vec<(u8, Field)>);

impl Entity {
    fn position(&self, field: u8) -> Result<usize, usize> {
        self.0.binary_search_by_key(&field, |(id, _)| *id)
    }

    pub fn fields(&self) -> impl Iterator<Item = (u8, &Field)> {
        self.0.iter().map(|(id, field)| (*id, field))
    }

    pub fn get_mut(&mut self, field: u8) -> Option<&mut Field> {
        let index = self.position(field).ok()?;
        Some(&mut self.0[index].1)
    }

    /// The field, inserting `new()` if it does not exist. The flag reports that.
    pub fn get_or_insert(&mut self, field: u8, new: impl FnOnce() -> Field) -> (&mut Field, bool) {
        let (index, inserted) = match self.position(field) {
            Ok(index) => (index, false),
            Err(index) => {
                self.0.insert(index, (field, new()));
                (index, true)
            }
        };
        (&mut self.0[index].1, inserted)
    }
}

#[derive(Debug)]
pub(super) enum Collection {
    Map(BTreeMap<SmolStr, EntityVal>),
    Array(Vec<EntityVal>),
}

impl Collection {
    pub fn len(&self) -> usize {
        match self {
            Self::Map(map) => map.len(),
            Self::Array(items) => items.len(),
        }
    }

    fn values(&self) -> Box<dyn Iterator<Item = &EntityVal> + '_> {
        match self {
            Self::Map(map) => Box::new(map.values()),
            Self::Array(items) => Box::new(items.iter()),
        }
    }

    /// Call `emit` with each operation needed to rebuild the whole collection.
    pub fn operations(&self, id: i32, scratch: &mut Vec<u8>, mut emit: impl FnMut(&[u8])) {
        let mut send = |scratch: &mut Vec<u8>| {
            emit(scratch);
            scratch.clear();
        };
        scratch.clear();
        match self {
            Self::Map(map) => {
                write_op(scratch, op::MAP_NEW, id);
                send(scratch);
                for (key, value) in map {
                    write_map_set(scratch, id, key, value);
                    send(scratch);
                }
            }
            Self::Array(items) => {
                write_array_len(scratch, id, items.len() as u32);
                send(scratch);
                for (index, value) in items.iter().enumerate() {
                    write_array_set(scratch, id, index as u32, value);
                    send(scratch);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Store {
    pub entities: FxHashMap<i32, Entity>,
    pub field_count: usize,
    pub collections: FxHashMap<i32, Collection>,
    /// Map entries plus array slots across all collections.
    pub elements: usize,
}

impl Store {
    pub fn contains_field(&self, entity: i32, field: u8) -> bool {
        self.entities
            .get(&entity)
            .is_some_and(|e| e.position(field).is_ok())
    }

    pub fn field_mut(&mut self, entity: i32, field: u8) -> Option<&mut Field> {
        self.entities.get_mut(&entity)?.get_mut(field)
    }

    /// Nodes referenced by `node`, whether it is an entity or a collection.
    /// [`Self::children`] without those behind a `.view()` field.
    pub fn public_children(&self, node: i32, out: &mut Vec<i32>) {
        if let Some(entity) = self.entities.get(&node) {
            let public = entity.fields().filter(|(_, f)| !f.view);
            out.extend(public.filter_map(|(_, f)| f.current.child()));
        }
        if let Some(collection) = self.collections.get(&node) {
            out.extend(collection.values().filter_map(EntityVal::child));
        }
    }

    pub fn children(&self, node: i32, out: &mut Vec<i32>) {
        if let Some(entity) = self.entities.get(&node) {
            out.extend(entity.fields().filter_map(|(_, f)| f.current.child()));
        }
        if let Some(collection) = self.collections.get(&node) {
            out.extend(collection.values().filter_map(EntityVal::child));
        }
    }
}
