//! Reading a state operation stream.

use engine_webrtc_protocol::state::kind;

use super::value::EntityValue;

/// Cursor over a state operation stream; every read fails on truncation.
pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }

    pub(super) fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    pub(super) fn word(&mut self) -> Option<[u8; 4]> {
        self.take(4)?.try_into().ok()
    }

    pub(super) fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.word()?))
    }

    pub(super) fn text(&mut self) -> Option<String> {
        let len = self.u16()? as usize;
        Some(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    pub(super) fn value(&mut self) -> Option<EntityValue> {
        Some(match self.u8()? {
            kind::I32 => EntityValue::I32(self.i32()?),
            kind::F32 => EntityValue::F32(f32::from_le_bytes(self.word()?)),
            kind::BOOL => EntityValue::Bool(self.u8()? != 0),
            kind::STR => EntityValue::Str(self.text()?),
            kind::REF => EntityValue::Ref(self.i32()?),
            _ => return None,
        })
    }
}
