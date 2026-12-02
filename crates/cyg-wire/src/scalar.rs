//! The scalar type table and a per-type read/write trait.

use bytes::{Buf, BufMut};

use crate::Reader;

/// A wire scalar. `name()` is the type tag used in schema JSON (`"i32"`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scalar {
    I8,
    U8,
    Bool,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
}

impl Scalar {
    /// Every scalar, in table order.
    pub const ALL: [Scalar; 11] = [
        Scalar::I8,
        Scalar::U8,
        Scalar::Bool,
        Scalar::I16,
        Scalar::U16,
        Scalar::I32,
        Scalar::U32,
        Scalar::I64,
        Scalar::U64,
        Scalar::F32,
        Scalar::F64,
    ];

    /// The scalar named `name` (`"u16"`, `"bool"`, ...).
    pub fn from_name(name: &str) -> Option<Scalar> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// Schema tag, also the Rust type name.
    pub const fn name(self) -> &'static str {
        match self {
            Scalar::I8 => "i8",
            Scalar::U8 => "u8",
            Scalar::Bool => "bool",
            Scalar::I16 => "i16",
            Scalar::U16 => "u16",
            Scalar::I32 => "i32",
            Scalar::U32 => "u32",
            Scalar::I64 => "i64",
            Scalar::U64 => "u64",
            Scalar::F32 => "f32",
            Scalar::F64 => "f64",
        }
    }

    /// Bytes on the wire.
    pub const fn size(self) -> usize {
        match self {
            Scalar::I8 | Scalar::U8 | Scalar::Bool => 1,
            Scalar::I16 | Scalar::U16 => 2,
            Scalar::I32 | Scalar::U32 | Scalar::F32 => 4,
            Scalar::I64 | Scalar::U64 | Scalar::F64 => 8,
        }
    }

    /// TypeScript type: 64-bit integers are `bigint` (a JS number is exact only up to 2^53).
    pub const fn ts(self) -> &'static str {
        match self {
            Scalar::Bool => "boolean",
            Scalar::I64 | Scalar::U64 => "bigint",
            _ => "number",
        }
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Scalar::F32 | Scalar::F64)
    }

    /// `(min, max)` of an integer type (`None` for `bool` and floats).
    pub const fn int_range(self) -> Option<(i128, i128)> {
        Some(match self {
            Scalar::U8 => (0, u8::MAX as i128),
            Scalar::U16 => (0, u16::MAX as i128),
            Scalar::U32 => (0, u32::MAX as i128),
            Scalar::U64 => (0, u64::MAX as i128),
            Scalar::I8 => (i8::MIN as i128, i8::MAX as i128),
            Scalar::I16 => (i16::MIN as i128, i16::MAX as i128),
            Scalar::I32 => (i32::MIN as i128, i32::MAX as i128),
            Scalar::I64 => (i64::MIN as i128, i64::MAX as i128),
            Scalar::Bool | Scalar::F32 | Scalar::F64 => return None,
        })
    }

    /// Read one value as an `f64` (64-bit ints may lose precision, as in JS).
    pub fn read_f64(self, r: &mut Reader<'_>) -> Option<f64> {
        Some(match self {
            Scalar::I8 => f64::from(r.i8()?),
            Scalar::U8 => f64::from(r.u8()?),
            Scalar::Bool => f64::from(u8::from(r.bool()?)),
            Scalar::I16 => f64::from(r.i16()?),
            Scalar::U16 => f64::from(r.u16()?),
            Scalar::I32 => f64::from(r.i32()?),
            Scalar::U32 => f64::from(r.u32()?),
            Scalar::I64 => r.i64()? as f64,
            Scalar::U64 => r.u64()? as f64,
            Scalar::F32 => f64::from(r.f32()?),
            Scalar::F64 => r.f64()?,
        })
    }
}

/// A Rust number with a wire encoding (little-endian).
pub trait WireNum: Copy {
    const SCALAR: Scalar;
    fn read(r: &mut Reader<'_>) -> Option<Self>;
    fn write<B: BufMut>(self, out: &mut B);
}

macro_rules! wire_num {
    ($t:ty, $scalar:ident, $get:ident, $put:ident) => {
        impl WireNum for $t {
            const SCALAR: Scalar = Scalar::$scalar;
            #[inline]
            fn read(r: &mut Reader<'_>) -> Option<Self> {
                r.0.$get().ok()
            }
            #[inline]
            fn write<B: BufMut>(self, out: &mut B) {
                out.$put(self);
            }
        }
    };
}

wire_num!(i8, I8, try_get_i8, put_i8);
wire_num!(u8, U8, try_get_u8, put_u8);
wire_num!(i16, I16, try_get_i16_le, put_i16_le);
wire_num!(u16, U16, try_get_u16_le, put_u16_le);
wire_num!(i32, I32, try_get_i32_le, put_i32_le);
wire_num!(u32, U32, try_get_u32_le, put_u32_le);
wire_num!(i64, I64, try_get_i64_le, put_i64_le);
wire_num!(u64, U64, try_get_u64_le, put_u64_le);
wire_num!(f32, F32, try_get_f32_le, put_f32_le);
wire_num!(f64, F64, try_get_f64_le, put_f64_le);
