//! Lightweight schema descriptor and deterministic wire hash for WASM/client handshakes.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;

use crate::error::SchemaError;
use crate::flags::FieldFlags;
use crate::packet::{PatchOp, WireValue};

pub const DESCRIPTOR_MAGIC: [u8; 4] = *b"CYGS";
pub const DESCRIPTOR_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum WireKind {
    Bool,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    Vec2,
    Vec3,
    String,
    Bytes,
}

impl WireKind {
    pub fn matches_value(self, val: &WireValue) -> bool {
        matches!(
            (self, val),
            (WireKind::Bool, WireValue::Bool(_))
                | (WireKind::I8, WireValue::I8(_))
                | (WireKind::U8, WireValue::U8(_))
                | (WireKind::I16, WireValue::I16(_))
                | (WireKind::U16, WireValue::U16(_))
                | (WireKind::I32, WireValue::I32(_))
                | (WireKind::U32, WireValue::U32(_))
                | (WireKind::F32, WireValue::F32(_))
                | (WireKind::Vec2, WireValue::Vec2(_))
                | (WireKind::Vec3, WireValue::Vec3(_))
                | (WireKind::String, WireValue::Str(_))
                | (WireKind::Bytes, WireValue::Bytes(_))
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct SchemaField {
    pub name: String,
    pub kind: WireKind,
    pub flags: u8,
}

impl SchemaField {
    pub fn field_flags(&self) -> FieldFlags {
        FieldFlags::from_bits_truncate(self.flags)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct SchemaDescriptor {
    pub magic: [u8; 4],
    pub version: u16,
    pub schema_name: String,
    pub fields: Vec<SchemaField>,
    pub hash: u64,
}

impl SchemaDescriptor {
    pub fn new(schema_name: impl Into<String>, fields: Vec<SchemaField>) -> Self {
        let schema_name = schema_name.into();
        let hash = wire_hash(&schema_name, &fields);
        Self {
            magic: DESCRIPTOR_MAGIC,
            version: DESCRIPTOR_VERSION,
            schema_name,
            fields,
            hash,
        }
    }

    /// Returns precomputed `(private_mask, owner_only_mask, view_mask)` as `u64` bitmasks
    /// for up to 64 schema fields. Each mask has bit `(1 << idx)` set if the field contains
    /// that flag.
    #[inline]
    pub fn flag_masks(&self) -> (u64, u64, u64) {
        let mut private_mask = 0u64;
        let mut owner_only_mask = 0u64;
        let mut view_mask = 0u64;
        for (i, f) in self.fields.iter().enumerate().take(64) {
            let flags = f.field_flags();
            let bit = 1u64 << i;
            if flags.contains(FieldFlags::PRIVATE) {
                private_mask |= bit;
            }
            if flags.contains(FieldFlags::OWNER_ONLY) {
                owner_only_mask |= bit;
            }
            if flags.contains(FieldFlags::VIEW) {
                view_mask |= bit;
            }
        }
        (private_mask, owner_only_mask, view_mask)
    }

    pub fn validate_op(&self, field_idx: u8, op: &PatchOp) -> Result<(), SchemaError> {
        let field = self
            .fields
            .get(field_idx as usize)
            .ok_or(SchemaError::FieldMismatch { field_idx })?;
        match op {
            PatchOp::Set(val) | PatchOp::MapSet { value: val, .. } | PatchOp::ArrayPush(val) => {
                if !field.kind.matches_value(val) {
                    return Err(SchemaError::FieldMismatch { field_idx });
                }
            }
            PatchOp::MapRemove { .. } | PatchOp::ArrayRemove { .. } => {}
        }
        Ok(())
    }

    pub fn field_flags(&self, field_idx: u8) -> FieldFlags {
        self.fields
            .get(field_idx as usize)
            .map(SchemaField::field_flags)
            .unwrap_or_else(FieldFlags::empty)
    }

    pub fn encode(&self) -> Vec<u8> {
        bitcode::encode(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, SchemaError> {
        let desc: Self = bitcode::decode(bytes)?;
        if desc.magic != DESCRIPTOR_MAGIC {
            return Err(SchemaError::InvalidDescriptor("magic mismatch"));
        }
        if desc.version != DESCRIPTOR_VERSION {
            return Err(SchemaError::InvalidDescriptor("unsupported descriptor version"));
        }
        Ok(desc)
    }
}

/// Deterministic 64-bit `XXH3` hash of schema name + fields for client/server handshake verification.
pub fn wire_hash(name: &str, fields: &[SchemaField]) -> u64 {
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    hasher.update(name.as_bytes());
    for f in fields {
        hasher.update(f.name.as_bytes());
        hasher.update(&[f.kind as u8, f.flags]);
    }
    hasher.digest()
}

/// Optional typed join-options key-value wrapper.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinOptionsMeta {
    pub room_variant: SmolStr,
    pub json: serde_json::Value,
}
