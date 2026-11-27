//! Reading the synced state.

use smallvec::SmallVec;

use super::{ClientState, Collection, EntityValue, write_str};

impl ClientState {
    /// Entity id of the room's root state object.
    pub fn root(&self) -> Option<i32> {
        self.root
    }

    pub fn collection(&self, id: i32) -> Option<&Collection> {
        self.collections.get(&id)
    }

    pub fn collection_ids(&self) -> SmallVec<[i32; 64]> {
        self.collections.keys().copied().collect()
    }

    pub fn get_ref(&self, entity_id: i32, name: &str) -> Option<i32> {
        match self.get_field(entity_id, name)? {
            EntityValue::Ref(id) => Some(*id),
            _ => None,
        }
    }

    /// All fields of an entity: `[count u16]` then per field
    /// `[name len u16][name][kind u8][value]`.
    pub fn dump_entity(&self, entity_id: i32) -> Option<Vec<u8>> {
        let fields = self.entities.get(&entity_id)?;
        let named: SmallVec<[(&str, &EntityValue); 16]> = fields
            .iter()
            .filter_map(|(id, value)| Some((self.fields.get(id)?.name.as_str(), value)))
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(&(named.len() as u16).to_le_bytes());
        for (name, value) in named {
            write_str(&mut out, name);
            value.write(&mut out);
        }
        Some(out)
    }

    /// A collection: `[type u8: 1 map, 2 array][count u32]` then per element
    /// `[key len u16][key][kind u8][value]` (maps) or `[kind u8][value]`
    /// (arrays; kind 0 marks a missing slot).
    pub fn dump_collection(&self, id: i32) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        match self.collections.get(&id)? {
            Collection::Map(map) => {
                out.push(1);
                out.extend_from_slice(&(map.len() as u32).to_le_bytes());
                for (key, value) in map {
                    write_str(&mut out, key);
                    value.write(&mut out);
                }
            }
            Collection::Array(items) => {
                out.push(2);
                out.extend_from_slice(&(items.len() as u32).to_le_bytes());
                for item in items {
                    match item {
                        Some(value) => value.write(&mut out),
                        None => out.push(0),
                    }
                }
            }
        }
        Some(out)
    }

    /// Discard all synced state without events, before resynchronising.
    pub fn reset_state(&mut self) {
        self.entities.clear();
        self.collections.clear();
        self.root = None;
        self.reset_time();
        self.commands.clear();
        self.spawns.clear();
        self.predicted_events.clear();
        self.prediction.drift.reset();
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.drift.reset();
        }
    }

    pub fn get_field(&self, entity_id: i32, name: &str) -> Option<&EntityValue> {
        // Resolve per entity: different schema classes may reuse a field name.
        self.entities
            .get(&entity_id)?
            .iter()
            .find(|(id, _)| self.fields.get(id).is_some_and(|m| m.name == name))
            .map(|(_, value)| value)
    }

    pub fn get_f32(&self, entity_id: i32, name: &str) -> Option<f32> {
        match self.get_field(entity_id, name)? {
            EntityValue::F32(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_i32(&self, entity_id: i32, name: &str) -> Option<i32> {
        match self.get_field(entity_id, name)? {
            EntityValue::I32(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_bool(&self, entity_id: i32, name: &str) -> Option<bool> {
        match self.get_field(entity_id, name)? {
            EntityValue::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn get_str(&self, entity_id: i32, name: &str) -> Option<&str> {
        match self.get_field(entity_id, name)? {
            EntityValue::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn entity_ids(&self) -> SmallVec<[i32; 64]> {
        self.entities.keys().copied().collect()
    }

    pub fn schema_fields(&self) -> Vec<(u8, u8, &str)> {
        self.fields
            .iter()
            .map(|(&id, m)| (id, m.kind, m.name.as_str()))
            .collect()
    }
}
