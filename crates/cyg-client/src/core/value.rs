//! Synced values, collections and their encoding.

use std::collections::BTreeMap;

use bytes::BufMut;
use engine_webrtc_protocol::state::kind;
use smol_str::SmolStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldMeta {
    pub kind: u8,
    pub name: SmolStr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EntityValue {
    I32(i32),
    F32(f32),
    Bool(bool),
    Str(SmolStr),
    /// Id of a nested entity or collection.
    Ref(i32),
}

impl EntityValue {
    /// Wire kind code.
    pub fn kind(&self) -> u8 {
        match self {
            Self::I32(_) => kind::I32,
            Self::F32(_) => kind::F32,
            Self::Bool(_) => kind::BOOL,
            Self::Str(_) => kind::STR,
            Self::Ref(_) => kind::REF,
        }
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.put_u8(self.kind());
        match self {
            Self::I32(v) | Self::Ref(v) => out.put_i32_le(*v),
            Self::F32(v) => out.put_f32_le(*v),
            Self::Bool(v) => out.put_u8(u8::from(*v)),
            Self::Str(s) => write_str(out, s),
        }
    }
}

pub(crate) fn write_str(out: &mut Vec<u8>, text: &str) {
    let len = text.len().min(u16::MAX as usize);
    out.put_u16_le(len as u16);
    out.put_slice(&text.as_bytes()[..len]);
}

#[derive(Debug, Clone, PartialEq)]
pub enum Collection {
    Map(BTreeMap<String, EntityValue>),
    Array(Vec<Option<EntityValue>>),
}
