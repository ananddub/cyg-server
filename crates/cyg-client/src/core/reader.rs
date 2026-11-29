//! Reading a state operation stream via `bytes::Buf`.

use bytes::Buf;
use engine_webrtc_protocol::state::kind;
use smol_str::SmolStr;

use super::value::EntityValue;

/// Cursor over a state operation stream; every read fails safely on truncation.
pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    #[inline]
    pub(super) fn u8(&mut self) -> Option<u8> {
        self.0.try_get_u8().ok()
    }

    #[inline]
    fn u16(&mut self) -> Option<u16> {
        self.0.try_get_u16_le().ok()
    }

    #[inline]
    pub(super) fn u32(&mut self) -> Option<u32> {
        self.0.try_get_u32_le().ok()
    }

    #[inline]
    pub(super) fn i32(&mut self) -> Option<i32> {
        self.0.try_get_i32_le().ok()
    }

    #[inline]
    fn f32(&mut self) -> Option<f32> {
        self.0.try_get_f32_le().ok()
    }

    #[inline]
    fn i64(&mut self) -> Option<i64> {
        self.0.try_get_i64_le().ok()
    }

    #[inline]
    fn u64(&mut self) -> Option<u64> {
        self.0.try_get_u64_le().ok()
    }

    #[inline]
    fn f64(&mut self) -> Option<f64> {
        self.0.try_get_f64_le().ok()
    }

    pub(super) fn text(&mut self) -> Option<String> {
        let len = self.u16()? as usize;
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(String::from_utf8_lossy(head).into_owned())
    }

    fn smol_text(&mut self) -> Option<SmolStr> {
        let len = self.u16()? as usize;
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(match std::str::from_utf8(head) {
            Ok(s) => SmolStr::new(s),
            Err(_) => SmolStr::from(String::from_utf8_lossy(head)),
        })
    }

    pub(super) fn value(&mut self) -> Option<EntityValue> {
        Some(match self.u8()? {
            kind::I32 => EntityValue::I32(self.i32()?),
            kind::F32 => EntityValue::F32(self.f32()?),
            kind::BOOL => EntityValue::Bool(self.u8()? != 0),
            kind::STR => EntityValue::Str(self.smol_text()?),
            kind::REF => EntityValue::Ref(self.i32()?),
            kind::I64 => EntityValue::I64(self.i64()?),
            kind::U64 => EntityValue::U64(self.u64()?),
            kind::F64 => EntityValue::F64(self.f64()?),
            kind::VEC2 => EntityValue::Vec2([self.f32()?, self.f32()?]),
            kind::VEC3 => EntityValue::Vec3([self.f32()?, self.f32()?, self.f32()?]),
            _ => return None,
        })
    }
}
