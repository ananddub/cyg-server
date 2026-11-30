//! Synced values and the encoding of single state operations.

use cyg_wire::WriteExt;
use cyg_wire::bytes::BufMut;
use engine_webrtc_protocol::state::{kind, op};
use smol_str::SmolStr;

#[derive(Debug, Clone, PartialEq)]
pub enum EntityVal {
    I32(i32),
    F32(f32),
    Bool(bool),
    /// Short strings are stored inline and long ones shared, so clones are cheap.
    Str(SmolStr),
    /// Id of a nested entity or collection.
    Ref(i32),
    I64(i64),
    U64(u64),
    F64(f64),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
}

impl EntityVal {
    pub(super) fn child(&self) -> Option<i32> {
        match self {
            Self::Ref(id) => Some(*id),
            _ => None,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::I32(v) => {
                out.put_u8(kind::I32);
                out.put_i32_le(*v);
            }
            Self::F32(v) => {
                out.put_u8(kind::F32);
                out.put_f32_le(*v);
            }
            Self::Bool(v) => {
                out.put_u8(kind::BOOL);
                out.put_bool(*v);
            }
            Self::Str(s) => {
                out.put_u8(kind::STR);
                out.put_str_u16(s);
            }
            Self::Ref(v) => {
                out.put_u8(kind::REF);
                out.put_i32_le(*v);
            }
            Self::I64(v) => {
                out.put_u8(kind::I64);
                out.put_i64_le(*v);
            }
            Self::U64(v) => {
                out.put_u8(kind::U64);
                out.put_u64_le(*v);
            }
            Self::F64(v) => {
                out.put_u8(kind::F64);
                out.put_f64_le(*v);
            }
            Self::Vec2([x, y]) => {
                out.put_u8(kind::VEC2);
                out.put_vec2(*x, *y);
            }
            Self::Vec3([x, y, z]) => {
                out.put_u8(kind::VEC3);
                out.put_vec3(*x, *y, *z);
            }
        }
    }
}

// Each writer appends exactly one operation to `out`.

/// An operation without operands (`REMOVE`, `ROOT`, `MAP_NEW`, `COLLECTION_DROP`).
pub(super) fn write_op(out: &mut Vec<u8>, code: u8, id: i32) {
    out.put_u8(code);
    out.put_i32_le(id);
}

pub(super) fn write_field(out: &mut Vec<u8>, entity: i32, field: u8, value: &EntityVal) {
    write_op(out, op::UPSERT, entity);
    out.put_u8(field);
    value.write(out);
}

pub(super) fn write_field_clear(out: &mut Vec<u8>, entity: i32, field: u8) {
    write_op(out, op::FIELD_CLEAR, entity);
    out.put_u8(field);
}

pub(super) fn write_map_set(out: &mut Vec<u8>, id: i32, key: &str, value: &EntityVal) {
    write_op(out, op::MAP_SET, id);
    out.put_str_u16(key);
    value.write(out);
}

pub(super) fn write_map_delete(out: &mut Vec<u8>, id: i32, key: &str) {
    write_op(out, op::MAP_DELETE, id);
    out.put_str_u16(key);
}

pub(super) fn write_array_set(out: &mut Vec<u8>, id: i32, index: u32, value: &EntityVal) {
    write_op(out, op::ARRAY_SET, id);
    out.put_u32_le(index);
    value.write(out);
}

pub(super) fn write_array_len(out: &mut Vec<u8>, id: i32, len: u32) {
    write_op(out, op::ARRAY_LEN, id);
    out.put_u32_le(len);
}

/// Bytes `stamp_state` appends: `[OP_TIME][tick i32][server_ms u32]`.
pub(crate) const STAMP_LEN: usize = 9;

/// Close a state payload with the tick and server time it is from.
pub(crate) fn stamp_state(frame: &mut Vec<u8>, tick: i32, server_ms: u32) {
    write_op(frame, op::TIME, tick);
    frame.put_u32_le(server_ms);
}
