//! Colyseus-style nested `Schema` (`Nested<T>`), `ArraySchema<T>`, and `MapSchema<V>`
//! compatible with `cyg-client`'s `kind::REF` / `op::ARRAY_*` / `op::MAP_*` decoder.

use std::borrow::{Borrow, Cow};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicI32, Ordering};

use engine_webrtc_protocol::state::op;
use serde::{Deserialize, Serialize};

use crate::state::{KIND_REF, StateSync, SyncField};

static NEXT_NODE_ID: AtomicI32 = AtomicI32::new(1_000_000);

#[inline]
pub fn next_node_id() -> i32 {
    NEXT_NODE_ID.fetch_add(1, Ordering::Relaxed)
}

#[inline]
fn push_str_bytes(out: &mut Vec<u8>, s: &str) {
    let mut len = s.len().min(u16::MAX as usize);
    while !s.is_char_boundary(len) {
        len -= 1;
    }
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&s.as_bytes()[..len]);
}

/// Nested `#[derive(StateSync)]` struct embedded inside another `#[derive(StateSync)]` struct (`kind::REF`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nested<T: StateSync> {
    node_id: i32,
    pub inner: T,
}

impl<T: StateSync> Default for Nested<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: StateSync> Nested<T> {
    pub fn new(inner: T) -> Self {
        T::register();
        Self {
            node_id: next_node_id(),
            inner,
        }
    }

    #[inline]
    pub fn node_id(&self) -> i32 {
        self.node_id
    }
}

impl<T: StateSync> From<T> for Nested<T> {
    fn from(inner: T) -> Self {
        Self::new(inner)
    }
}

impl<T: StateSync> Deref for Nested<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<T: StateSync> DerefMut for Nested<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<T: StateSync> SyncField for Nested<T> {
    const KIND: u8 = KIND_REF;

    #[inline]
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.node_id.to_le_bytes());
    }

    #[inline]
    fn field_eq(&self, other: &Self) -> bool {
        self.node_id == other.node_id
    }

    fn register_children() {
        T::register();
    }

    fn encode_children_snapshot(&self, out: &mut Vec<u8>) {
        self.inner.snapshot_into(self.node_id, out);
    }

    fn diff_children(&self, prev: &mut Self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>) {
        if self.node_id != prev.node_id {
            self.inner.snapshot_into(self.node_id, rel);
            prev.node_id = self.node_id;
            prev.inner = self.inner.clone();
        } else {
            self.inner.diff_and_sync(self.node_id, &mut prev.inner, rel, unrel);
        }
    }
}

/// Colyseus-style synced array (`op::ARRAY_SET` / `op::ARRAY_LEN`) usable inside `#[derive(StateSync)]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArraySchema<T: SyncField + Clone + Default + PartialEq + 'static> {
    node_id: i32,
    items: Vec<T>,
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> Default for ArraySchema<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> ArraySchema<T> {
    pub fn new() -> Self {
        T::register_children();
        Self {
            node_id: next_node_id(),
            items: Vec::new(),
        }
    }

    #[inline]
    pub fn node_id(&self) -> i32 {
        self.node_id
    }

    #[inline]
    pub fn push(&mut self, val: T) {
        self.items.push(val);
    }

    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        self.items.pop()
    }

    #[inline]
    pub fn get_mut(&mut self, idx: usize) -> Option<&mut T> {
        self.items.get_mut(idx)
    }

    #[inline]
    pub fn insert(&mut self, index: usize, element: T) {
        self.items.insert(index, element);
    }

    #[inline]
    pub fn remove(&mut self, index: usize) -> T {
        self.items.remove(index)
    }

    #[inline]
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    #[inline]
    pub fn clear(&mut self) {
        self.items.clear();
    }
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> Deref for ArraySchema<T> {
    type Target = Vec<T>;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> DerefMut for ArraySchema<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.items
    }
}

fn push_array_set<T: SyncField>(out: &mut Vec<u8>, arr_id: i32, index: usize, val: &T) {
    out.push(op::ARRAY_SET);
    out.extend_from_slice(&arr_id.to_le_bytes());
    out.extend_from_slice(&(index as u32).to_le_bytes());
    out.push(T::KIND);
    val.encode_value(out);
}

/// Little-endian node id of a `KIND_REF` element (all-zero if it does not encode as 4 bytes).
fn ref_id_bytes<T: SyncField>(item: &T) -> [u8; 4] {
    let mut tmp = Vec::with_capacity(4);
    item.encode_value(&mut tmp);
    tmp.as_slice().try_into().unwrap_or([0; 4])
}

fn push_array_len(out: &mut Vec<u8>, arr_id: i32, len: usize) {
    out.push(op::ARRAY_LEN);
    out.extend_from_slice(&arr_id.to_le_bytes());
    out.extend_from_slice(&(len as u32).to_le_bytes());
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> SyncField for ArraySchema<T> {
    const KIND: u8 = KIND_REF;

    #[inline]
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.node_id.to_le_bytes());
    }

    #[inline]
    fn field_eq(&self, other: &Self) -> bool {
        self.node_id == other.node_id
    }

    fn register_children() {
        T::register_children();
    }

    fn encode_children_snapshot(&self, out: &mut Vec<u8>) {
        push_array_len(out, self.node_id, self.items.len());
        for (i, item) in self.items.iter().enumerate() {
            push_array_set(out, self.node_id, i, item);
            item.encode_children_snapshot(out);
        }
    }

    fn diff_children(&self, prev: &mut Self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>) {
        if self.node_id != prev.node_id {
            self.encode_children_snapshot(rel);
            prev.node_id = self.node_id;
            prev.items = self.items.clone();
            return;
        }
        let old_len = prev.items.len();
        let new_len = self.items.len();
        if T::KIND == KIND_REF {
            // `insert` / `remove` shift entries between indices, so a node is only gone
            // when its id is absent from the new array, not when its old index is cut off.
            let moved = old_len != new_len
                || self
                    .items
                    .iter()
                    .zip(&prev.items)
                    .any(|(a, b)| !a.field_eq(b));
            if moved {
                let mut live: Vec<[u8; 4]> = Vec::with_capacity(new_len);
                for item in &self.items {
                    live.push(ref_id_bytes(item));
                }
                for dropped in &prev.items {
                    let id = ref_id_bytes(dropped);
                    if !live.contains(&id) {
                        rel.push(op::REMOVE);
                        rel.extend_from_slice(&id);
                    }
                }
            }
        }
        if new_len < old_len {
            push_array_len(rel, self.node_id, new_len);
            prev.items.truncate(new_len);
        }
        for (i, item) in self.items.iter().enumerate() {
            if i >= prev.items.len() {
                push_array_set(rel, self.node_id, i, item);
                item.encode_children_snapshot(rel);
                prev.items.push(item.clone());
            } else if !item.field_eq(&prev.items[i]) {
                push_array_set(rel, self.node_id, i, item);
                item.encode_children_snapshot(rel);
                prev.items[i] = item.clone();
            } else {
                item.diff_children(&mut prev.items[i], rel, unrel);
            }
        }
    }
}

/// Key types supported by [`MapSchema`] (`String`, `i32`, `u32`, `i64`, `u64`).
pub trait MapKey: Ord + Clone + 'static {
    fn as_map_key(&self) -> Cow<'_, str>;
}

impl MapKey for String {
    #[inline]
    fn as_map_key(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}

macro_rules! int_map_key {
    ($($ty:ty),*) => {$(
        impl MapKey for $ty {
            #[inline]
            fn as_map_key(&self) -> Cow<'_, str> {
                Cow::Owned(self.to_string())
            }
        }
    )*};
}
int_map_key!(i32, u32, i64, u64);

/// Value types supported by [`MapSchema`]: primitives (`i32`, `f32`, `Vec2`, `Vec3`, `String`, ...),
/// nested collections (`Nested<T>`, `ArraySchema<T>`, `MapSchema<V, K>`), and `#[derive(StateSync)]` structs.
pub trait MapValue: Clone + Default + PartialEq + 'static {
    const KIND: u8;
    const ALLOC_ENTRY_NODE: bool = false;
    fn encode_map_value(&self, node_id: i32, out: &mut Vec<u8>);
    fn map_value_eq(&self, other: &Self) -> bool;
    #[inline]
    fn register_map_children() {}
    #[inline]
    fn encode_map_children_snapshot(&self, _node_id: i32, _out: &mut Vec<u8>) {}
    #[inline]
    fn diff_map_children(
        &self,
        _node_id: i32,
        _prev: &mut Self,
        _rel: &mut Vec<u8>,
        _unrel: &mut Vec<u8>,
    ) {
    }
}

macro_rules! sync_field_map_value {
    ($($ty:ty),*) => {$(
        impl MapValue for $ty {
            const KIND: u8 = <$ty as SyncField>::KIND;
            #[inline]
            fn encode_map_value(&self, _node_id: i32, out: &mut Vec<u8>) {
                SyncField::encode_value(self, out);
            }
            #[inline]
            fn map_value_eq(&self, other: &Self) -> bool {
                SyncField::field_eq(self, other)
            }
        }
    )*};
}
sync_field_map_value!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, bool, String, glam::Vec2, glam::Vec3);

impl<T: StateSync> MapValue for Nested<T> {
    const KIND: u8 = KIND_REF;
    #[inline]
    fn encode_map_value(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_value(self, out);
    }
    #[inline]
    fn map_value_eq(&self, other: &Self) -> bool {
        SyncField::field_eq(self, other)
    }
    #[inline]
    fn register_map_children() {
        <Self as SyncField>::register_children();
    }
    #[inline]
    fn encode_map_children_snapshot(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_children_snapshot(self, out);
    }
    #[inline]
    fn diff_map_children(
        &self,
        _node_id: i32,
        prev: &mut Self,
        rel: &mut Vec<u8>,
        unrel: &mut Vec<u8>,
    ) {
        SyncField::diff_children(self, prev, rel, unrel);
    }
}

impl<T: SyncField + Clone + Default + PartialEq + 'static> MapValue for ArraySchema<T> {
    const KIND: u8 = KIND_REF;
    #[inline]
    fn encode_map_value(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_value(self, out);
    }
    #[inline]
    fn map_value_eq(&self, other: &Self) -> bool {
        SyncField::field_eq(self, other)
    }
    #[inline]
    fn register_map_children() {
        <Self as SyncField>::register_children();
    }
    #[inline]
    fn encode_map_children_snapshot(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_children_snapshot(self, out);
    }
    #[inline]
    fn diff_map_children(
        &self,
        _node_id: i32,
        prev: &mut Self,
        rel: &mut Vec<u8>,
        unrel: &mut Vec<u8>,
    ) {
        SyncField::diff_children(self, prev, rel, unrel);
    }
}

impl<V: MapValue, K: MapKey> MapValue for MapSchema<V, K> {
    const KIND: u8 = KIND_REF;
    #[inline]
    fn encode_map_value(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_value(self, out);
    }
    #[inline]
    fn map_value_eq(&self, other: &Self) -> bool {
        SyncField::field_eq(self, other)
    }
    #[inline]
    fn register_map_children() {
        <Self as SyncField>::register_children();
    }
    #[inline]
    fn encode_map_children_snapshot(&self, _node_id: i32, out: &mut Vec<u8>) {
        SyncField::encode_children_snapshot(self, out);
    }
    #[inline]
    fn diff_map_children(
        &self,
        _node_id: i32,
        prev: &mut Self,
        rel: &mut Vec<u8>,
        unrel: &mut Vec<u8>,
    ) {
        SyncField::diff_children(self, prev, rel, unrel);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MapEntry<V> {
    node_id: i32,
    value: V,
}

/// Colyseus-style synced map (`op::MAP_NEW` / `op::MAP_SET` / `op::MAP_DELETE`)
/// supporting `String` and integer (`i32`, `u32`, `i64`, `u64`) keys and both primitive
/// `SyncField` values and `#[derive(StateSync)]` structs directly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapSchema<V: MapValue, K: MapKey = String> {
    node_id: i32,
    entries: BTreeMap<K, MapEntry<V>>,
}

impl<V: MapValue, K: MapKey> Default for MapSchema<V, K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: MapValue, K: MapKey> MapSchema<V, K> {
    pub fn new() -> Self {
        V::register_map_children();
        Self {
            node_id: next_node_id(),
            entries: BTreeMap::new(),
        }
    }

    #[inline]
    pub fn node_id(&self) -> i32 {
        self.node_id
    }

    #[inline]
    pub fn insert(&mut self, key: impl Into<K>, val: V) -> Option<V> {
        let entry = MapEntry {
            node_id: if V::ALLOC_ENTRY_NODE { next_node_id() } else { 0 },
            value: val,
        };
        self.entries.insert(key.into(), entry).map(|e| e.value)
    }

    #[inline]
    pub fn remove<Q: ?Sized>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Ord,
    {
        self.entries.remove(key).map(|e| e.value)
    }

    #[inline]
    pub fn get<Q: ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord,
    {
        self.entries.get(key).map(|e| &e.value)
    }

    #[inline]
    pub fn get_mut<Q: ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Ord,
    {
        self.entries.get_mut(key).map(|e| &mut e.value)
    }

    #[inline]
    pub fn contains_key<Q: ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Ord,
    {
        self.entries.contains_key(key)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.entries.iter().map(|(k, e)| (k, &e.value))
    }

    #[inline]
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
        self.entries.iter_mut().map(|(k, e)| (k, &mut e.value))
    }
}

fn push_map_new(out: &mut Vec<u8>, map_id: i32) {
    out.push(op::MAP_NEW);
    out.extend_from_slice(&map_id.to_le_bytes());
}

fn push_map_set<V: MapValue>(out: &mut Vec<u8>, map_id: i32, key: &str, entry: &MapEntry<V>) {
    out.push(op::MAP_SET);
    out.extend_from_slice(&map_id.to_le_bytes());
    push_str_bytes(out, key);
    out.push(V::KIND);
    entry.value.encode_map_value(entry.node_id, out);
}

fn push_map_delete(out: &mut Vec<u8>, map_id: i32, key: &str) {
    out.push(op::MAP_DELETE);
    out.extend_from_slice(&map_id.to_le_bytes());
    push_str_bytes(out, key);
}

impl<V: MapValue, K: MapKey> SyncField for MapSchema<V, K> {
    const KIND: u8 = KIND_REF;

    #[inline]
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.node_id.to_le_bytes());
    }

    #[inline]
    fn field_eq(&self, other: &Self) -> bool {
        self.node_id == other.node_id
    }

    fn register_children() {
        V::register_map_children();
    }

    fn encode_children_snapshot(&self, out: &mut Vec<u8>) {
        push_map_new(out, self.node_id);
        for (k, entry) in &self.entries {
            let key_str = k.as_map_key();
            push_map_set(out, self.node_id, &key_str, entry);
            entry.value.encode_map_children_snapshot(entry.node_id, out);
        }
    }

    fn diff_children(&self, prev: &mut Self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>) {
        if self.node_id != prev.node_id {
            self.encode_children_snapshot(rel);
            prev.node_id = self.node_id;
            prev.entries = self.entries.clone();
            return;
        }
        // Removed keys
        prev.entries.retain(|k, old_entry| {
            if self.entries.contains_key(k) {
                true
            } else {
                if V::KIND == KIND_REF {
                    let mut tmp = Vec::with_capacity(4);
                    old_entry.value.encode_map_value(old_entry.node_id, &mut tmp);
                    if tmp.len() == 4 {
                        rel.push(op::REMOVE);
                        rel.extend_from_slice(&tmp);
                    }
                }
                let key_str = k.as_map_key();
                push_map_delete(rel, self.node_id, &key_str);
                false
            }
        });

        // Added or updated keys
        for (k, entry) in &self.entries {
            let key_str = k.as_map_key();
            match prev.entries.get_mut(k) {
                None => {
                    push_map_set(rel, self.node_id, &key_str, entry);
                    entry.value.encode_map_children_snapshot(entry.node_id, rel);
                    prev.entries.insert(k.clone(), entry.clone());
                }
                Some(prev_entry)
                    if (V::ALLOC_ENTRY_NODE && entry.node_id != prev_entry.node_id)
                        || !entry.value.map_value_eq(&prev_entry.value) =>
                {
                    push_map_set(rel, self.node_id, &key_str, entry);
                    entry.value.encode_map_children_snapshot(entry.node_id, rel);
                    *prev_entry = entry.clone();
                }
                Some(prev_entry) => {
                    entry.value.diff_map_children(
                        entry.node_id,
                        &mut prev_entry.value,
                        rel,
                        unrel,
                    );
                }
            }
        }
    }
}
