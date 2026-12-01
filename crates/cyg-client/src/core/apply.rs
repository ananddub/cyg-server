//! State operations: how a server delta changes the cache.

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;

use super::protocol::*;
use super::reader::Reader;
use super::{ClientEvent, ClientState, Collection, EntityValue};
use crate::changes::{Slot, Tracker};

/// Highest array length accepted from the server.
const MAX_ARRAY_LEN: usize = 65_536;

impl ClientState {
    pub(super) fn apply_state_delta(&mut self, buf: &[u8]) {
        let mut reader = Reader::new(buf);
        self.packet_stamp = None;
        // Applied in tick order: a late frame must not undo a newer one.
        self.ticks.frame = Self::frame_tick(buf);
        self.ticks.touched = false;
        // A truncated or unknown operation ends the packet.
        while !reader.is_empty() {
            if self.apply_operation(&mut reader).is_none() {
                break;
            }
        }
        self.commit_unstamped();
        // A stamped frame is also a timed one: server time, last acked input.
        if let Some(server_ms) = self.packet_stamp.take() {
            let input_seq = self.command_ack().map_or(0, |(seq, _)| seq);
            self.push_event(ClientEvent::Timed {
                server_ms,
                input_seq,
                payload: buf.to_vec(),
            });
        }
        // The state of this tick, for the acknowledgement that names it.
        if let Some(tick) = self.ticks.frame.take()
            && std::mem::take(&mut self.ticks.touched)
        {
            self.record_sample(tick);
        }
        // With nothing pending, any state is current.
        if self.pending_commands().len() == 0 {
            self.capture_server_values();
        }
        self.push_event(ClientEvent::StateUpdated);
    }

    fn is_predicted_entity(&self, id: i32) -> bool {
        self.predictor.as_ref().is_some_and(|p| p.entity == id)
            || self.sim_reconciler.bindings().iter().any(|b| b.entity_id == id)
    }

    /// The map `id`, created if needed; `None` if `id` is an array.
    fn map_mut(
        &mut self,
        id: i32,
    ) -> Option<(&mut BTreeMap<String, EntityValue>, Option<&mut Tracker>)> {
        let tracker = &mut self.tracker;
        let collection = self.collections.entry(id).or_insert_with(|| {
            if let Some(tracker) = tracker.as_deref_mut() {
                tracker.node(id);
            }
            Collection::Map(BTreeMap::new())
        });
        match collection {
            Collection::Map(map) => Some((map, tracker.as_deref_mut())),
            Collection::Array(_) => None,
        }
    }

    /// The array `id`, created if needed; `None` if `id` is a map.
    fn array_mut(
        &mut self,
        id: i32,
    ) -> Option<(&mut Vec<Option<EntityValue>>, Option<&mut Tracker>)> {
        let tracker = &mut self.tracker;
        let collection = self.collections.entry(id).or_insert_with(|| {
            if let Some(tracker) = tracker.as_deref_mut() {
                tracker.node(id);
                tracker.length(id);
            }
            Collection::Array(Vec::new())
        });
        match collection {
            Collection::Array(items) => Some((items, tracker.as_deref_mut())),
            Collection::Map(_) => None,
        }
    }

    /// Resize an array, forgetting what truncated slots referred to.
    fn resize_array(
        items: &mut Vec<Option<EntityValue>>,
        tracker: Option<&mut Tracker>,
        id: i32,
        len: usize,
    ) {
        if len == items.len() {
            return;
        }
        if let Some(tracker) = tracker {
            for (index, old) in items.iter().enumerate().skip(len) {
                tracker.dropped(Slot::Index(id, index as u32), old.as_ref());
            }
            tracker.length(id);
        }
        items.resize(len, None);
    }

    /// Remove an entity or collection and record what went with it.
    fn remove_collection(&mut self, id: i32) -> bool {
        let Some(collection) = self.collections.remove(&id) else {
            return false;
        };
        if let Some(tracker) = self.tracker.as_deref_mut() {
            match collection {
                Collection::Map(map) => {
                    for (key, old) in map {
                        tracker.dropped(Slot::Key(id, key), Some(&old));
                    }
                }
                Collection::Array(items) => {
                    for (index, old) in items.iter().enumerate() {
                        tracker.dropped(Slot::Index(id, index as u32), old.as_ref());
                    }
                }
            }
            tracker.node_removed(id);
        }
        true
    }

    fn apply_operation(&mut self, reader: &mut Reader<'_>) -> Option<()> {
        let code = reader.u8()?;
        let id = reader.i32()?;
        match code {
            OP_UPSERT => {
                let field = reader.u8()?;
                let value = reader.value()?;
                if let Some(tick) = self.ticks.frame
                    && self.is_predicted_entity(id)
                {
                    // even from a frame older than what already set it: the state of its tick
                    self.ticks.touched = true;
                    if let Some(number) = super::predict::number(&value) {
                        self.ticks.note(id, field, tick, number);
                    }
                }
                if !self.ticks.admit(id, field) {
                    return Some(());
                }
                self.record_smoothed(id, field, &value);
                let tracker = &mut self.tracker;
                let fields = self.entities.entry(id).or_insert_with(|| {
                    if let Some(tracker) = tracker.as_deref_mut() {
                        tracker.node(id);
                    }
                    FxHashMap::default()
                });
                if let Some(tracker) = tracker.as_deref_mut()
                    && fields.get(&field) != Some(&value)
                {
                    tracker.slot(Slot::Field(id, field), fields.get(&field), Some(&value));
                }
                fields.insert(field, value);
            }
            OP_REMOVE => {
                self.ticks.forget_entity(id);
                self.smooth.remove_entity(id);
                self.interp.remove(id);
                if self.predictor.as_ref().is_some_and(|p| p.entity == id) {
                    self.predictor = None;
                }
                if let Some(local_id) = self.spawns.on_server_removed(id) {
                    self.push_event(ClientEvent::SpawnRemoved {
                        local_id,
                        server_entity_id: id,
                    });
                }
                let was_collection = self.remove_collection(id);
                let entity = self.entities.remove(&id);
                let existed = entity.is_some();
                if let (Some(fields), Some(tracker)) = (entity, self.tracker.as_deref_mut()) {
                    for (field, old) in fields {
                        tracker.dropped(Slot::Field(id, field), Some(&old));
                    }
                    tracker.node_removed(id);
                }
                if existed || !was_collection {
                    self.push_event(ClientEvent::EntityRemoved(id));
                }
            }
            OP_MAP_SET => {
                let key = reader.text()?;
                let value = reader.value()?;
                let (map, tracker) = self.map_mut(id)?;
                if let Some(tracker) = tracker
                    && map.get(&key) != Some(&value)
                {
                    tracker.slot(Slot::Key(id, key.clone()), map.get(&key), Some(&value));
                }
                map.insert(key, value);
            }
            OP_MAP_DELETE => {
                let key = reader.text()?;
                let (map, tracker) = self.map_mut(id)?;
                if let Some(old) = map.remove(&key)
                    && let Some(tracker) = tracker
                {
                    tracker.dropped(Slot::Key(id, key), Some(&old));
                }
            }
            OP_ARRAY_SET => {
                let index = reader.u32()? as usize;
                let value = reader.value()?;
                if index >= MAX_ARRAY_LEN {
                    return None;
                }
                let (items, mut tracker) = self.array_mut(id)?;
                if index >= items.len() {
                    Self::resize_array(items, tracker.as_deref_mut(), id, index + 1);
                }
                if let Some(tracker) = tracker
                    && items[index].as_ref() != Some(&value)
                {
                    tracker.slot(
                        Slot::Index(id, index as u32),
                        items[index].as_ref(),
                        Some(&value),
                    );
                }
                items[index] = Some(value);
            }
            OP_ARRAY_LEN => {
                let len = reader.u32()? as usize;
                if len > MAX_ARRAY_LEN {
                    return None;
                }
                let (items, tracker) = self.array_mut(id)?;
                Self::resize_array(items, tracker, id, len);
            }
            OP_ROOT => {
                self.root = Some(id);
                if let Some(tracker) = self.tracker.as_deref_mut() {
                    tracker.root();
                }
            }
            OP_FIELD_CLEAR => {
                let field = reader.u8()?;
                self.ticks.forget_field(id, field);
                self.smooth.remove_field(id, field);
                if let Some(old) = self.entities.get_mut(&id).and_then(|f| f.remove(&field))
                    && let Some(tracker) = self.tracker.as_deref_mut()
                {
                    tracker.dropped(Slot::Field(id, field), Some(&old));
                }
            }
            OP_COLLECTION_DROP => {
                self.remove_collection(id);
            }
            OP_MAP_NEW => {
                self.map_mut(id)?;
            }
            // The node id carries the server tick.
            OP_TIME => {
                let server_ms = reader.u32()?;
                self.packet_stamp = Some(server_ms);
                let time = self.stamp_state(id as u32, server_ms);
                self.smooth.commit(time);
            }
            _ => return None,
        }
        Some(())
    }
}
