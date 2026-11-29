//! Synced values and the encoding of single state operations.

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
                out.push(kind::I32);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::F32(v) => {
                out.push(kind::F32);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::Bool(v) => {
                out.push(kind::BOOL);
                out.push(u8::from(*v));
            }
            Self::Str(s) => {
                out.push(kind::STR);
                write_str(out, s);
            }
            Self::Ref(v) => {
                out.push(kind::REF);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::I64(v) => {
                out.push(kind::I64);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::U64(v) => {
                out.push(kind::U64);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::F64(v) => {
                out.push(kind::F64);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Self::Vec2([x, y]) => {
                out.push(kind::VEC2);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
            Self::Vec3([x, y, z]) => {
                out.push(kind::VEC3);
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
                out.extend_from_slice(&z.to_le_bytes());
            }
        }
    }
}

fn write_str(out: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    let len = bytes.len().min(u16::MAX as usize);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
}

// Each writer appends exactly one operation to `out`.

/// An operation without operands (`REMOVE`, `ROOT`, `MAP_NEW`, `COLLECTION_DROP`).
pub(super) fn write_op(out: &mut Vec<u8>, code: u8, id: i32) {
    out.push(code);
    out.extend_from_slice(&id.to_le_bytes());
}

pub(super) fn write_field(out: &mut Vec<u8>, entity: i32, field: u8, value: &EntityVal) {
    write_op(out, op::UPSERT, entity);
    out.push(field);
    value.write(out);
}

pub(super) fn write_field_clear(out: &mut Vec<u8>, entity: i32, field: u8) {
    write_op(out, op::FIELD_CLEAR, entity);
    out.push(field);
}

pub(super) fn write_map_set(out: &mut Vec<u8>, id: i32, key: &str, value: &EntityVal) {
    write_op(out, op::MAP_SET, id);
    write_str(out, key);
    value.write(out);
}

pub(super) fn write_map_delete(out: &mut Vec<u8>, id: i32, key: &str) {
    write_op(out, op::MAP_DELETE, id);
    write_str(out, key);
}

pub(super) fn write_array_set(out: &mut Vec<u8>, id: i32, index: u32, value: &EntityVal) {
    write_op(out, op::ARRAY_SET, id);
    out.extend_from_slice(&index.to_le_bytes());
    value.write(out);
}

pub(super) fn write_array_len(out: &mut Vec<u8>, id: i32, len: u32) {
    write_op(out, op::ARRAY_LEN, id);
    out.extend_from_slice(&len.to_le_bytes());
}

/// Close a state payload with the tick and server time it is from.
pub(crate) fn stamp_state(frame: &mut Vec<u8>, tick: i32, server_ms: u32) {
    write_op(frame, op::TIME, tick);
    frame.extend_from_slice(&server_ms.to_le_bytes());
}
