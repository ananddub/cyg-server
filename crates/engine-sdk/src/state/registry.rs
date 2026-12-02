//! Deterministic field-ID registry, batch registration, and target-optimal `SdkOnce`.

use cyg_wire::bytes::BufMut as _;
use std::sync::{LazyLock, Mutex, PoisonError};

use rustc_hash::FxHashMap;

use super::{OP_UPSERT, SyncField};

struct FieldRegistry {
    by_key: FxHashMap<(&'static str, u8), u8>,
    by_id: [Option<(&'static str, u8)>; 256],
    len: usize,
}

impl Default for FieldRegistry {
    fn default() -> Self {
        Self {
            by_key: FxHashMap::default(),
            by_id: [None; 256],
            len: 0,
        }
    }
}

/// Deterministic FNV-1a hash of `(name, kind)` folded into `0..=255`.
const fn hash_field_slot(name: &str, kind: u8) -> u8 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h ^= kind as u32;
    h = h.wrapping_mul(0x0100_0193);
    ((h ^ (h >> 8) ^ (h >> 16) ^ (h >> 24)) & 0xFF) as u8
}

/// Target-optimal one-time cell: lock-free `OnceCell` on single-threaded `wasm32`,
/// `OnceLock` on multi-threaded native targets.
#[doc(hidden)]
pub struct SdkOnce<T> {
    #[cfg(target_arch = "wasm32")]
    inner: std::cell::OnceCell<T>,
    #[cfg(not(target_arch = "wasm32"))]
    inner: std::sync::OnceLock<T>,
}

#[cfg(target_arch = "wasm32")]
// SAFETY: wasm32-unknown-unknown is single-threaded.
unsafe impl<T> Sync for SdkOnce<T> {}

impl<T> SdkOnce<T> {
    pub const fn new() -> Self {
        Self {
            #[cfg(target_arch = "wasm32")]
            inner: std::cell::OnceCell::new(),
            #[cfg(not(target_arch = "wasm32"))]
            inner: std::sync::OnceLock::new(),
        }
    }

    #[inline]
    pub fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
        self.inner.get_or_init(f)
    }
}

/// Field ids shared by every state type of the room: deterministic `(name, kind)` hash
/// with linear probing on collision so IDs never shift with plugin registration order.
static FIELD_REGISTRY: LazyLock<Mutex<FieldRegistry>> =
    LazyLock::new(|| Mutex::new(FieldRegistry::default()));

/// Resolve wire IDs for a batch of fields in a single lock acquisition and at most one
/// `register_schema` host call.
pub fn register_fields<const N: usize>(fields: [(&'static str, u8); N]) -> [u8; N] {
    let mut ids = [0u8; N];
    let descriptor = {
        let mut reg = FIELD_REGISTRY
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        for (i, &(name, kind)) in fields.iter().enumerate() {
            if let Some(&id) = reg.by_key.get(&(name, kind)) {
                ids[i] = id;
                continue;
            }
            assert!(reg.len < 256, "more than 256 distinct synced fields");
            let mut slot = hash_field_slot(name, kind);
            while reg.by_id[slot as usize].is_some() {
                slot = slot.wrapping_add(1);
            }
            reg.by_key.insert((name, kind), slot);
            reg.by_id[slot as usize] = Some((name, kind));
            reg.len += 1;
            ids[i] = slot;
            changed = true;
        }
        changed.then(|| describe(&reg.by_id, reg.len))
    };
    if let Some(descriptor) = descriptor {
        crate::abi::register_schema(&descriptor);
    }
    ids
}

/// Wire id of a field, assigning (and announcing to the host) new ones.
pub fn field_id(name: &'static str, kind: u8) -> u8 {
    register_fields([(name, kind)])[0]
}

/// The schema descriptor sent to clients: `id:kind:name,...`.
pub fn schema_descriptor() -> String {
    let reg = FIELD_REGISTRY
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    describe(&reg.by_id, reg.len)
}

#[inline]
fn push_u8_ascii(out: &mut String, v: u8) {
    if v >= 100 {
        out.push((b'0' + (v / 100)) as char);
    }
    if v >= 10 {
        out.push((b'0' + ((v / 10) % 10)) as char);
    }
    out.push((b'0' + (v % 10)) as char);
}

fn describe(fields: &[Option<(&'static str, u8)>; 256], count: usize) -> String {
    let mut out = String::with_capacity(count * 16);
    for (id, entry) in fields.iter().enumerate() {
        let Some((name, kind)) = entry else {
            continue;
        };
        if !out.is_empty() {
            out.push(',');
        }
        push_u8_ascii(&mut out, id as u8);
        out.push(':');
        push_u8_ascii(&mut out, *kind);
        out.push(':');
        out.push_str(name);
    }
    out
}

/// One synced field in a `#[derive(StateSync)]` const table: drives `descriptor()`, id
/// registration and the TypeScript definition from a single source.
#[derive(Clone, Copy, Debug)]
pub struct FieldMeta {
    pub name: &'static str,
    pub kind: u8,
    pub reliable: bool,
}

/// [`register_fields`] over a const [`FieldMeta`] table (non-generic over the field types).
pub fn register_meta<const N: usize>(meta: &[FieldMeta; N]) -> [u8; N] {
    let mut entries = [("", 0u8); N];
    let mut i = 0;
    while i < N {
        entries[i] = (meta[i].name, meta[i].kind);
        i += 1;
    }
    register_fields(entries)
}

/// Reliable / unreliable destination selection, shared by every field (non-generic).
#[inline]
pub fn pick_dst<'a>(reliable: bool, rel: &'a mut Vec<u8>, unrel: &'a mut Vec<u8>) -> &'a mut Vec<u8> {
    if reliable { rel } else { unrel }
}

/// The `op, entity, id, kind` header of an upsert (non-generic: one copy for all field types).
#[inline]
pub fn push_field_header(buf: &mut Vec<u8>, entity_id: i32, id: u8, kind: u8) {
    buf.push(OP_UPSERT);
    buf.put_i32_le(entity_id);
    buf.push(id);
    buf.push(kind);
}

/// Append one field upsert operation using a pre-resolved wire ID (zero lock overhead).
#[inline]
pub fn push_field_id<V: SyncField>(buf: &mut Vec<u8>, entity_id: i32, id: u8, val: &V) {
    push_field_header(buf, entity_id, id, V::KIND);
    val.encode_value(buf);
}

/// Upsert `val` (plus its nested snapshot) into the reliable or unreliable buffer.
#[inline]
pub fn emit_field<V: SyncField>(
    rel: &mut Vec<u8>,
    unrel: &mut Vec<u8>,
    reliable: bool,
    entity_id: i32,
    id: u8,
    val: &V,
) {
    emit_field_snapshot(pick_dst(reliable, rel, unrel), entity_id, id, val);
}

/// Upsert `val` plus its nested snapshot into `buf`.
#[inline]
pub fn emit_field_snapshot<V: SyncField>(buf: &mut Vec<u8>, entity_id: i32, id: u8, val: &V) {
    push_field_id(buf, entity_id, id, val);
    val.encode_children_snapshot(buf);
}

/// Append one field upsert operation.
pub fn push_field<V: SyncField>(buf: &mut Vec<u8>, entity_id: i32, name: &'static str, val: &V) {
    push_field_id(buf, entity_id, field_id(name, V::KIND), val);
}
