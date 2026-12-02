//! Colyseus-style `#[derive(StateSync)]` state synchronization with reliable/unreliable auto-diff & snapshots.
//!
//! The wire format is the one `cyg-client` decodes: a stream of
//! `[OP_UPSERT][entity i32][field u8][kind u8][value]` and `[OP_REMOVE][entity i32]`.

mod private;
mod registry;
mod tracker;
mod view;

pub use private::{Private, PrivateMap};
pub use registry::{
    FieldMeta, SdkOnce, emit_field, emit_field_snapshot, field_id, pick_dst, push_field,
    push_field_header, push_field_id, register_fields, register_meta, schema_descriptor,
};
pub use tracker::{MapTracker, StateTracker};
pub use view::{IntoEntityId, StateView};

use cyg_wire::WriteExt as _;
use engine_webrtc_protocol::state::{kind, op};

use crate::ctx::NetCtx;

pub const OP_UPSERT: u8 = op::UPSERT;
pub const OP_REMOVE: u8 = op::REMOVE;

pub const KIND_I32: u8 = kind::I32;
pub const KIND_F32: u8 = kind::F32;
pub const KIND_BOOL: u8 = kind::BOOL;
pub const KIND_STR: u8 = kind::STR;
pub const KIND_REF: u8 = kind::REF;
pub const KIND_I64: u8 = kind::I64;
pub const KIND_U64: u8 = kind::U64;
pub const KIND_F64: u8 = kind::F64;
pub const KIND_VEC2: u8 = kind::VEC2;
pub const KIND_VEC3: u8 = kind::VEC3;

/// A value type that can be replicated to clients.
pub trait SyncField {
    const KIND: u8;
    /// True only for `Private<T>` so broadcast diff/snapshot can skip it at compile time.
    const IS_PRIVATE: bool = false;
    fn encode_value(&self, out: &mut Vec<u8>);
    /// Bitwise/value equality used by delta diffing (treats identical `NaN` bit patterns as equal).
    fn field_eq(&self, other: &Self) -> bool;
    /// Register any nested schema fields (no-op for primitives).
    #[inline]
    fn register_children() {}
    /// Emit child collection/entity operations on initial snapshot (no-op for primitives).
    #[inline]
    fn encode_children_snapshot(&self, _out: &mut Vec<u8>) {}
    /// Diff nested collections/entities into `rel` / `unrel` (no-op for primitives).
    #[inline]
    fn diff_children(&self, _prev: &mut Self, _rel: &mut Vec<u8>, _unrel: &mut Vec<u8>) {}
    /// Sync a `Private<T>` field directly to its owner client (`O(1)`).
    /// When `force` is `true` (initial entity add), sends even if `self == prev`.
    #[inline]
    fn sync_private(
        &self,
        _entity_id: i32,
        _field_id: u8,
        _reliable: bool,
        _force: bool,
        _prev: &mut Self,
        _scratch: &mut Vec<u8>,
        _net: &NetCtx,
    ) -> bool {
        false
    }
    /// Append a `Private<T>` field into `buf` only when `pid` matches its owner.
    #[inline]
    fn snapshot_private(&self, _entity_id: i32, _field_id: u8, _pid: i32, _buf: &mut Vec<u8>) {}
}

macro_rules! int_sync_field {
    ($($ty:ty),*) => {$(
        impl SyncField for $ty {
            const KIND: u8 = KIND_I32;
            fn encode_value(&self, out: &mut Vec<u8>) {
                out.put_num(i32::from(*self));
            }
            fn field_eq(&self, other: &Self) -> bool {
                self == other
            }
        }
    )*};
}
int_sync_field!(i8, u8, i16, u16, i32);

impl SyncField for u32 {
    const KIND: u8 = KIND_I32;
    /// Sent as the same 32 bits; read it back with `as u32`.
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(*self);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl SyncField for f32 {
    const KIND: u8 = KIND_F32;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(*self);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self.to_bits() == other.to_bits()
    }
}

impl SyncField for bool {
    const KIND: u8 = KIND_BOOL;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }
    fn field_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl SyncField for String {
    const KIND: u8 = KIND_STR;
    fn encode_value(&self, out: &mut Vec<u8>) {
        debug_assert!(
            self.len() <= u16::MAX as usize,
            "synced string truncated from {} to {} bytes",
            self.len(),
            u16::MAX
        );
        let mut len = self.len().min(u16::MAX as usize);
        while !self.is_char_boundary(len) {
            len -= 1;
        }
        out.put_num(len as u16);
        out.extend_from_slice(&self.as_bytes()[..len]);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl SyncField for i64 {
    const KIND: u8 = KIND_I64;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(*self);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl SyncField for u64 {
    const KIND: u8 = KIND_U64;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(*self);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl SyncField for f64 {
    const KIND: u8 = KIND_F64;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(*self);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self.to_bits() == other.to_bits()
    }
}

impl SyncField for glam::Vec2 {
    const KIND: u8 = KIND_VEC2;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(self.x);
        out.put_num(self.y);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self.x.to_bits() == other.x.to_bits() && self.y.to_bits() == other.y.to_bits()
    }
}

impl SyncField for glam::Vec3 {
    const KIND: u8 = KIND_VEC3;
    fn encode_value(&self, out: &mut Vec<u8>) {
        out.put_num(self.x);
        out.put_num(self.y);
        out.put_num(self.z);
    }
    fn field_eq(&self, other: &Self) -> bool {
        self.x.to_bits() == other.x.to_bits()
            && self.y.to_bits() == other.y.to_bits()
            && self.z.to_bits() == other.z.to_bits()
    }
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

/// Uniform interface for [`StateTracker`], [`MapTracker`], and [`PrivateMap`] so rooms can
/// flush/snapshot multiple trackers cleanly.
pub trait Syncable {
    /// What this field is on the client's entity-id map ([`EntityKind::Map`] = one id block, [`EntityKind::Singleton`] =
    /// one id after the last block). The default (`None`) takes no part. Used by [`EntityBinder`].
    #[inline]
    fn entity_kind(&self) -> EntityKind {
        EntityKind::None
    }
    /// Receive the wire id (singleton) or the first wire id of the block (map) the client expects. See [`EntityBinder`].
    #[inline]
    fn bind_entity_id(&mut self, _base: i32) {}
    fn send_snapshot_to(&self, net: &NetCtx, pid: i32);
    fn flush_to(&mut self, net: &NetCtx) -> bool;
    #[inline]
    fn send_snapshot_with_view(&self, net: &NetCtx, pid: i32, _view: &StateView) {
        self.send_snapshot_to(net, pid);
    }
    #[inline]
    fn flush_with_view(&mut self, net: &NetCtx, _view: &mut StateView) -> bool {
        self.flush_to(net)
    }
}

/// Width of one entity-id block on the wire: the client reads entity `eid` as kind block `eid / ENTITY_SPAN`, index
/// `eid % ENTITY_SPAN` (`SPAN` in the generated `cyg.gen.ts`).
pub const ENTITY_SPAN: i32 = 0x1_0000;

/// How a `#[sync]` room field takes part in the client's entity-id map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    /// Not part of it (e.g. `PrivateMap`).
    None,
    /// A `MapTracker`: one block of [`ENTITY_SPAN`] ids, blocks numbered in field order.
    Map,
    /// A `StateTracker`: one id, numbered in field order right after the last map block.
    Singleton,
}

/// Numbers the `#[sync]` fields of a room (`#[derive(AutoSync)]` drives it, in field order): the n-th map gets the
/// ids `n * ENTITY_SPAN ..`, the i-th singleton gets `maps * ENTITY_SPAN + i`. That is what the generated client
/// expects, so two maps (or a map and a default `StateTracker`) can never share a wire id. Static dispatch on
/// purpose: a `dyn Syncable` vtable would drag every `flush_to` (host imports) into the pure predict wasm.
#[derive(Debug, Clone, Copy)]
pub struct EntityBinder {
    maps: i32,
    next_map: i32,
    next_singleton: i32,
}

impl EntityBinder {
    /// `1` if `f` is a map block, else `0` (sum these over the fields to get `maps`).
    #[inline]
    pub fn is_map<S: Syncable>(f: &S) -> i32 {
        (f.entity_kind() == EntityKind::Map) as i32
    }

    /// `maps`: how many `#[sync]` fields are maps.
    #[inline]
    pub fn new(maps: i32) -> Self {
        Self { maps, next_map: 0, next_singleton: 0 }
    }

    /// Number the next field (call in field order).
    #[inline]
    pub fn bind<S: Syncable>(&mut self, f: &mut S) {
        match f.entity_kind() {
            EntityKind::Map => {
                f.bind_entity_id(self.next_map * ENTITY_SPAN);
                self.next_map += 1;
            }
            EntityKind::Singleton => {
                f.bind_entity_id(self.maps * ENTITY_SPAN + self.next_singleton);
                self.next_singleton += 1;
            }
            EntityKind::None => {}
        }
    }
}

/// Trait implemented automatically by `#[derive(StateSync)]` for dirty-field auto-diff and snapshots.
pub trait StateSync: Clone + Default + PartialEq + 'static {
    /// When `true` (via `#[sync(view_entity)]`), entities of this type are default-deny secret
    /// and are only replicated to clients explicitly granted visibility via [`StateView::show`].
    const ENTITY_SECRET: bool = false;

    fn descriptor() -> &'static [(&'static str, bool)];
    /// Auto-generated TypeScript interface definition for this state struct.
    fn ts_definition() -> &'static str {
        ""
    }
    /// Auto-generated typed TypeScript view class (`{Name}View`) wrapping `EntityView` with zero `Proxy`.
    fn ts_view_class() -> &'static str {
        ""
    }
    /// Whether this struct has any `#[sync(view)]` / `#[sync(view = tag)]` fields.
    #[inline]
    fn has_view_fields() -> bool {
        false
    }
    /// Announce every field to the host so clients can resolve names.
    fn register();
    /// Append changed public fields into caller buffers and update only dirty fields in `prev`.
    fn diff_and_sync(&self, entity_id: i32, prev: &mut Self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>);
    /// Sync any `Private<T>` fields directly to their owner clients (`O(1)` per dirty field).
    #[inline]
    fn flush_private(
        &self,
        _entity_id: i32,
        _force: bool,
        _prev: &mut Self,
        _scratch: &mut Vec<u8>,
        _net: &NetCtx,
    ) -> bool {
        false
    }
    /// Append changed `#[sync(view)]` fields matching `tag_mask` without mutating `prev`.
    #[inline]
    fn diff_view(
        &self,
        _entity_id: i32,
        _prev: &Self,
        _tag_mask: u64,
        _rel: &mut Vec<u8>,
        _unrel: &mut Vec<u8>,
    ) {
    }
    /// Append changed fields of entity `entity_id` into caller-provided scratch buffers.
    fn diff_into(&self, entity_id: i32, prev: &Self, rel: &mut Vec<u8>, unrel: &mut Vec<u8>) {
        let mut scratch = prev.clone();
        self.diff_and_sync(entity_id, &mut scratch, rel, unrel);
    }
    /// Append all public fields of entity `entity_id` into `buf`.
    fn snapshot_into(&self, entity_id: i32, buf: &mut Vec<u8>);
    /// Append any `Private<T>` fields owned by `pid` into `buf`.
    #[inline]
    fn snapshot_private_into(&self, _entity_id: i32, _pid: i32, _buf: &mut Vec<u8>) {}
    /// Append `#[sync(view)]` fields matching `tag_mask` into `buf`.
    #[inline]
    fn snapshot_view_into(&self, _entity_id: i32, _tag_mask: u64, _buf: &mut Vec<u8>) {}
    /// Changed fields of entity `entity_id`.
    fn diff_for(&self, entity_id: i32, prev: &Self) -> SplitPatch {
        let cap = Self::descriptor().len().saturating_mul(8);
        let mut rel = Vec::with_capacity(cap);
        let mut unrel = Vec::with_capacity(cap);
        self.diff_into(entity_id, prev, &mut rel, &mut unrel);
        SplitPatch {
            reliable: (!rel.is_empty()).then_some(rel),
            unreliable: (!unrel.is_empty()).then_some(unrel),
        }
    }
    /// All fields of entity `entity_id`.
    fn snapshot_for(&self, entity_id: i32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(Self::descriptor().len().saturating_mul(8));
        self.snapshot_into(entity_id, &mut buf);
        buf
    }

    fn diff_split(&self, prev: &Self) -> SplitPatch {
        self.diff_for(0, prev)
    }

    fn snapshot(&self) -> Vec<u8> {
        self.snapshot_for(0)
    }
}
