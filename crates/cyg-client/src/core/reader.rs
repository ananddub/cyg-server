//! Reading a state operation stream: [`cyg_wire::Reader`] plus the entity value kinds.

use std::ops::{Deref, DerefMut};

use engine_webrtc_protocol::state::kind;
use smol_str::SmolStr;

use super::value::EntityValue;

/// Cursor over a state operation stream; every read fails safely on truncation.
pub(super) struct Reader<'a>(cyg_wire::Reader<'a>);

impl<'a> Deref for Reader<'a> {
    type Target = cyg_wire::Reader<'a>;
    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Reader<'_> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a> Reader<'a> {
    #[inline]
    pub(super) fn new(buf: &'a [u8]) -> Self {
        Self(cyg_wire::Reader::new(buf))
    }

    pub(super) fn text(&mut self) -> Option<String> {
        self.0.string_u16_lossy()
    }

    fn smol_text(&mut self) -> Option<SmolStr> {
        let len = self.0.u16()? as usize;
        let head = self.0.bytes(len)?;
        Some(match std::str::from_utf8(head) {
            Ok(s) => SmolStr::new(s),
            Err(_) => SmolStr::from(String::from_utf8_lossy(head)),
        })
    }

    pub(super) fn value(&mut self) -> Option<EntityValue> {
        Some(match self.0.u8()? {
            kind::I32 => EntityValue::I32(self.0.i32()?),
            kind::F32 => EntityValue::F32(self.0.f32()?),
            kind::BOOL => EntityValue::Bool(self.0.u8()? != 0),
            kind::STR => EntityValue::Str(self.smol_text()?),
            kind::REF => EntityValue::Ref(self.0.i32()?),
            kind::I64 => EntityValue::I64(self.0.i64()?),
            kind::U64 => EntityValue::U64(self.0.u64()?),
            kind::F64 => EntityValue::F64(self.0.f64()?),
            kind::VEC2 => EntityValue::Vec2([self.0.f32()?, self.0.f32()?]),
            kind::VEC3 => EntityValue::Vec3([self.0.f32()?, self.0.f32()?, self.0.f32()?]),
            _ => return None,
        })
    }
}
