//! The CYG wire primitives, in one place.
//!
//! Every CYG payload is built from the same few pieces: little-endian scalars,
//! `u8`/`u16`-length strings, `u16` element counts, and `vec2`/`vec3` as 2/3 `f32`s.
//! [`Reader`] and [`Writer`] (and the [`WriteExt`] trait for any [`BufMut`]) are the
//! only implementation of those pieces; [`Scalar`] is the only table of scalar types.
//!
//! `no_std` + `alloc`; built on [`bytes::Buf`] / [`bytes::BufMut`].

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

pub use bytes;
use bytes::{Buf, BufMut};

mod scalar;
pub use scalar::{Scalar, WireNum};

/// Longest string a `u8`-length field carries.
pub const STR_U8_MAX: usize = u8::MAX as usize;
/// Most elements a `u16` count field carries.
pub const COUNT_U16_MAX: usize = u16::MAX as usize;

/// Cursor over a byte slice; every read fails safely (`None`) on truncation.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    #[inline]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    /// Bytes not read yet.
    #[inline]
    pub const fn rest(&self) -> &'a [u8] {
        self.0
    }

    #[inline]
    pub const fn remaining(&self) -> usize {
        self.0.len()
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Any wire number, little-endian.
    #[inline]
    pub fn num<T: WireNum>(&mut self) -> Option<T> {
        T::read(self)
    }

    #[inline]
    pub fn u8(&mut self) -> Option<u8> {
        self.0.try_get_u8().ok()
    }

    #[inline]
    pub fn i8(&mut self) -> Option<i8> {
        self.0.try_get_i8().ok()
    }

    #[inline]
    pub fn bool(&mut self) -> Option<bool> {
        self.u8().map(|b| b != 0)
    }

    #[inline]
    pub fn u16(&mut self) -> Option<u16> {
        self.0.try_get_u16_le().ok()
    }

    #[inline]
    pub fn i16(&mut self) -> Option<i16> {
        self.0.try_get_i16_le().ok()
    }

    #[inline]
    pub fn u32(&mut self) -> Option<u32> {
        self.0.try_get_u32_le().ok()
    }

    #[inline]
    pub fn i32(&mut self) -> Option<i32> {
        self.0.try_get_i32_le().ok()
    }

    #[inline]
    pub fn u64(&mut self) -> Option<u64> {
        self.0.try_get_u64_le().ok()
    }

    #[inline]
    pub fn i64(&mut self) -> Option<i64> {
        self.0.try_get_i64_le().ok()
    }

    #[inline]
    pub fn f32(&mut self) -> Option<f32> {
        self.0.try_get_f32_le().ok()
    }

    #[inline]
    pub fn f64(&mut self) -> Option<f64> {
        self.0.try_get_f64_le().ok()
    }

    /// An `f32` with NaN/infinity replaced by `0.0` (untrusted input).
    #[inline]
    pub fn f32_finite(&mut self) -> Option<f32> {
        self.f32().map(|v| if v.is_finite() { v } else { 0.0 })
    }

    /// An `f64` with NaN/infinity replaced by `0.0` (untrusted input).
    #[inline]
    pub fn f64_finite(&mut self) -> Option<f64> {
        self.f64().map(|v| if v.is_finite() { v } else { 0.0 })
    }

    /// `[x, y]`, each finite.
    #[inline]
    pub fn vec2(&mut self) -> Option<[f32; 2]> {
        Some([self.f32_finite()?, self.f32_finite()?])
    }

    /// `[x, y, z]`, each finite.
    #[inline]
    pub fn vec3(&mut self) -> Option<[f32; 3]> {
        Some([self.f32_finite()?, self.f32_finite()?, self.f32_finite()?])
    }

    /// The next `n` bytes.
    #[inline]
    pub fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    /// Skip `n` bytes.
    #[inline]
    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.bytes(n).map(|_| ())
    }

    /// `u8` length, then that many bytes of UTF-8 (`None` if malformed).
    #[inline]
    pub fn str_u8(&mut self) -> Option<&'a str> {
        let len = self.u8()? as usize;
        core::str::from_utf8(self.bytes(len)?).ok()
    }

    /// `u16` length, then that many bytes of UTF-8 (`None` if malformed).
    #[inline]
    pub fn str_u16(&mut self) -> Option<&'a str> {
        let len = self.u16()? as usize;
        core::str::from_utf8(self.bytes(len)?).ok()
    }

    /// Like [`Self::str_u16`] but replaces invalid UTF-8 instead of failing.
    #[inline]
    pub fn string_u16_lossy(&mut self) -> Option<String> {
        let len = self.u16()? as usize;
        Some(String::from_utf8_lossy(self.bytes(len)?).into_owned())
    }
}

/// Wire writes for any [`BufMut`] (`Vec<u8>`, `&mut [u8]`, ...).
pub trait WriteExt: BufMut + Sized {
    /// Any wire number, little-endian.
    #[inline]
    fn put_num<T: WireNum>(&mut self, v: T) {
        v.write(self);
    }

    #[inline]
    fn put_bool(&mut self, v: bool) {
        self.put_u8(u8::from(v));
    }

    #[inline]
    fn put_vec2(&mut self, x: f32, y: f32) {
        self.put_f32_le(x);
        self.put_f32_le(y);
    }

    #[inline]
    fn put_vec3(&mut self, x: f32, y: f32, z: f32) {
        self.put_f32_le(x);
        self.put_f32_le(y);
        self.put_f32_le(z);
    }

    /// `u16` count, capped at [`COUNT_U16_MAX`]; returns the count written so the caller
    /// emits exactly that many elements.
    #[inline]
    fn put_count_u16(&mut self, len: usize) -> usize {
        let n = len.min(COUNT_U16_MAX);
        self.put_u16_le(n as u16);
        n
    }

    /// `u8` length (capped at [`STR_U8_MAX`], cut on a char boundary), then the bytes.
    #[inline]
    fn put_str_u8(&mut self, s: &str) {
        let n = char_boundary(s, STR_U8_MAX);
        self.put_u8(n as u8);
        self.put_slice(&s.as_bytes()[..n]);
    }

    /// `u16` length (capped at [`COUNT_U16_MAX`], cut on a char boundary), then the bytes.
    #[inline]
    fn put_str_u16(&mut self, s: &str) {
        let n = char_boundary(s, COUNT_U16_MAX);
        self.put_u16_le(n as u16);
        self.put_slice(&s.as_bytes()[..n]);
    }

    /// `u16` length (capped at [`COUNT_U16_MAX`]), then that many raw bytes (no UTF-8 check).
    #[inline]
    fn put_bytes_u16(&mut self, b: &[u8]) {
        let n = b.len().min(COUNT_U16_MAX);
        self.put_u16_le(n as u16);
        self.put_slice(&b[..n]);
    }

    /// A scalar of type `ty` from a JS-style number, truncating like an `as` cast.
    fn put_scalar(&mut self, ty: Scalar, v: f64) {
        match ty {
            Scalar::I8 => self.put_i8(v as i8),
            Scalar::U8 => self.put_u8(v as u8),
            Scalar::Bool => self.put_u8(u8::from(v != 0.0)),
            Scalar::I16 => self.put_i16_le(v as i16),
            Scalar::U16 => self.put_u16_le(v as u16),
            Scalar::I32 => self.put_i32_le(v as i32),
            Scalar::U32 => self.put_u32_le(v as u32),
            Scalar::I64 => self.put_i64_le(v as i64),
            Scalar::U64 => self.put_u64_le(v as u64),
            Scalar::F32 => self.put_f32_le(v as f32),
            Scalar::F64 => self.put_f64_le(v),
        }
    }

    /// An integer of type `ty`; `false` (nothing written) if out of range or not an integer type.
    fn put_int_checked(&mut self, ty: Scalar, v: i128) -> bool {
        let Some((lo, hi)) = ty.int_range() else {
            return false;
        };
        if v < lo || v > hi {
            return false;
        }
        self.put_slice(&v.to_le_bytes()[..ty.size()]);
        true
    }
}

impl<B: BufMut> WriteExt for B {}

/// A named message frame `[tag][u16 kind-len][kind][payload]`; a kind over
/// [`COUNT_U16_MAX`] bytes is cut so the frame stays well formed.
pub fn named_message(tag: u8, kind: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + kind.len().min(COUNT_U16_MAX) + payload.len());
    out.put_u8(tag);
    out.put_bytes_u16(kind);
    out.put_slice(payload);
    out
}

/// Largest prefix of `s` at most `max` bytes that ends on a char boundary.
#[inline]
fn char_boundary(s: &str, max: usize) -> usize {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    n
}

/// Owned growable output buffer: a `Vec<u8>` with the [`WriteExt`] methods.
#[derive(Clone, Debug, Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    #[inline]
    pub fn new() -> Self {
        Self(Vec::new())
    }

    #[inline]
    pub fn with_capacity(n: usize) -> Self {
        Self(Vec::with_capacity(n))
    }

    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    #[inline]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

impl core::ops::Deref for Writer {
    type Target = Vec<u8>;
    #[inline]
    fn deref(&self) -> &Vec<u8> {
        &self.0
    }
}

impl core::ops::DerefMut for Writer {
    #[inline]
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        &mut self.0
    }
}

// SAFETY: forwards every method to `Vec<u8>`'s own `BufMut` implementation unchanged.
unsafe impl BufMut for Writer {
    #[inline]
    fn remaining_mut(&self) -> usize {
        self.0.remaining_mut()
    }

    #[inline]
    unsafe fn advance_mut(&mut self, cnt: usize) {
        // SAFETY: upheld by the caller, as for `Vec<u8>`.
        unsafe { self.0.advance_mut(cnt) }
    }

    #[inline]
    fn chunk_mut(&mut self) -> &mut bytes::buf::UninitSlice {
        self.0.chunk_mut()
    }

    #[inline]
    fn put_slice(&mut self, src: &[u8]) {
        self.0.put_slice(src);
    }
}

#[cfg(test)]
mod tests;
