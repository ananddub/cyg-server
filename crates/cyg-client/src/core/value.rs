//! Synced values, collections and their encoding.

use std::collections::BTreeMap;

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
    Str(String),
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
        out.push(self.kind());
        match self {
            Self::I32(v) | Self::Ref(v) => out.extend_from_slice(&v.to_le_bytes()),
            Self::F32(v) => out.extend_from_slice(&v.to_le_bytes()),
            Self::Bool(v) => out.push(u8::from(*v)),
            Self::Str(s) => write_str(out, s),
        }
    }
}

pub(crate) fn write_str(out: &mut Vec<u8>, text: &str) {
    let len = text.len().min(u16::MAX as usize);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&text.as_bytes()[..len]);
}

/// A synced `MapSchema` or `ArraySchema`.
#[derive(Debug, Clone, PartialEq)]
pub enum Collection {
    Map(BTreeMap<String, EntityValue>),
    /// `None` marks a slot whose value has not arrived.
    Array(Vec<Option<EntityValue>>),
}
