//! Property + fuzz tests for the wire codec (std test harness; the crate itself is `no_std`).

use cyg_wire::{named_message, Reader, Scalar, WireNum, WriteExt, Writer, COUNT_U16_MAX, STR_U8_MAX};
use cyg_wire::bytes::BufMut as _;
use proptest::prelude::*;

fn roundtrip<T: WireNum + PartialEq + core::fmt::Debug>(v: T) {
    let mut w = Writer::new();
    w.put_num(v);
    assert_eq!(w.len(), T::SCALAR.size());
    let mut r = Reader::new(w.as_slice());
    assert_eq!(r.num::<T>(), Some(v));
    assert!(r.is_empty());
    // every strict prefix is a safe failure
    for n in 0..w.len() {
        assert_eq!(Reader::new(&w[..n]).num::<T>(), None);
    }
}

proptest! {
    #[test]
    fn all_scalars_roundtrip(a: i8, b: u8, c: i16, d: u16, e: i32, f: u32, g: i64, h: u64, i: u32, j: u64) {
        roundtrip(a); roundtrip(b); roundtrip(c); roundtrip(d);
        roundtrip(e); roundtrip(f); roundtrip(g); roundtrip(h);
        roundtrip(f32::from_bits(i) .max(f32::MIN)); // NaN-free comparison
        roundtrip(f64::from_bits(j).max(f64::MIN));
    }

    #[test]
    fn named_accessors_match_num(v: u64) {
        let mut w = Writer::new();
        w.put_num(v);
        w.put_num(v as u32);
        w.put_num(v as i16);
        let mut r = Reader::new(&w);
        prop_assert_eq!(r.u64(), Some(v));
        prop_assert_eq!(r.u32(), Some(v as u32));
        prop_assert_eq!(r.i16(), Some(v as i16));
        prop_assert!(r.is_empty());
    }

    #[test]
    fn str_u8_roundtrips_truncated_on_boundary(s in ".{0,400}") {
        let mut w = Writer::new();
        w.put_str_u8(&s);
        let got = Reader::new(&w).str_u8().expect("valid utf-8, in bounds");
        prop_assert!(got.len() <= STR_U8_MAX);
        prop_assert!(s.starts_with(got));
        // maximal: the next char (if any) would not have fit
        if let Some(next) = s[got.len()..].chars().next() {
            prop_assert!(got.len() + next.len_utf8() > STR_U8_MAX);
        }
        prop_assert_eq!(w.len(), 1 + got.len());
    }

    #[test]
    fn str_u16_roundtrips(s in ".{0,200}") {
        let mut w = Writer::new();
        w.put_str_u16(&s);
        let mut r = Reader::new(&w);
        prop_assert_eq!(r.str_u16(), Some(s.as_str()));
        prop_assert!(r.is_empty());
        prop_assert_eq!(Reader::new(&w).string_u16_lossy(), Some(s.clone()));
    }

    #[test]
    fn truncated_string_never_panics(s in ".{0,50}", cut in 0usize..200) {
        let mut w = Writer::new();
        w.put_str_u16(&s);
        let cut = cut.min(w.len());
        let r = Reader::new(&w[..cut]).str_u16();
        prop_assert_eq!(r.is_some(), cut == w.len());
    }

    #[test]
    fn put_scalar_matches_read_f64_for_in_range(v in -128i32..=127) {
        for ty in Scalar::ALL {
            if ty == Scalar::Bool || ty == Scalar::U8 || ty == Scalar::U16 || ty == Scalar::U32 || ty == Scalar::U64 { continue; }
            let mut w = Writer::new();
            w.put_scalar(ty, f64::from(v));
            prop_assert_eq!(w.len(), ty.size());
            prop_assert_eq!(ty.read_f64(&mut Reader::new(&w)), Some(f64::from(v)));
        }
    }

    #[test]
    fn put_int_checked_agrees_with_range(v in any::<i128>(), idx in 0usize..11) {
        let ty = Scalar::ALL[idx];
        let mut w = Writer::new();
        let ok = w.put_int_checked(ty, v);
        match ty.int_range() {
            Some((lo, hi)) if (lo..=hi).contains(&v) => {
                prop_assert!(ok);
                prop_assert_eq!(w.len(), ty.size());
                let mut buf = [0u8; 16];
                buf[..w.len()].copy_from_slice(&w);
                // sign-extend for signed types
                if v < 0 { buf[w.len()..].fill(0xFF); }
                prop_assert_eq!(i128::from_le_bytes(buf), v);
            }
            _ => { prop_assert!(!ok); prop_assert!(w.is_empty()); }
        }
    }

    #[test]
    fn bytes_and_skip_bounds(data in proptest::collection::vec(any::<u8>(), 0..64), n in 0usize..100) {
        let mut r = Reader::new(&data);
        match r.bytes(n) {
            Some(b) => { prop_assert!(n <= data.len()); prop_assert_eq!(b, &data[..n]); prop_assert_eq!(r.remaining(), data.len() - n); }
            None => { prop_assert!(n > data.len()); prop_assert_eq!(r.remaining(), data.len()); }
        }
    }

    #[test]
    fn named_message_roundtrips(tag: u8, kind in proptest::collection::vec(any::<u8>(), 0..64), payload in proptest::collection::vec(any::<u8>(), 0..64)) {
        let f = named_message(tag, &kind, &payload);
        let mut r = Reader::new(&f);
        prop_assert_eq!(r.u8(), Some(tag));
        let n = r.u16().unwrap() as usize;
        prop_assert_eq!(r.bytes(n), Some(&kind[..]));
        prop_assert_eq!(r.rest(), &payload[..]);
    }
}

#[test]
fn str_u16_truncates_at_max_on_char_boundary() {
    // 3-byte chars: 65535 is not a multiple of 3 -> cut to 65535 - 65535 % 3 = 65535 (21845*3)
    let s = "€".repeat(30_000); // 90_000 bytes
    let mut w = Writer::new();
    w.put_str_u16(&s);
    let got = Reader::new(&w).str_u16().unwrap();
    assert_eq!(got.len(), 65_535 / 3 * 3);
    // 4-byte chars: 65535 % 4 == 3 -> cut to 65532
    let s = "😀".repeat(20_000);
    let mut w = Writer::new();
    w.put_str_u16(&s);
    assert_eq!(Reader::new(&w).str_u16().unwrap().len(), 65_532);
    // exactly max fits untouched
    let s = "a".repeat(COUNT_U16_MAX);
    let mut w = Writer::new();
    w.put_str_u16(&s);
    assert_eq!(Reader::new(&w).str_u16().unwrap().len(), COUNT_U16_MAX);
}

#[test]
fn empty_and_truncated_buffers() {
    let mut r = Reader::new(&[]);
    assert!(r.is_empty());
    assert_eq!(r.u8(), None);
    assert_eq!(r.u16(), None);
    assert_eq!(r.f64(), None);
    assert_eq!(r.vec2(), None);
    assert_eq!(r.str_u8(), None);
    assert_eq!(r.str_u16(), None);
    assert_eq!(r.string_u16_lossy(), None);
    assert_eq!(r.bytes(0), Some(&[][..]));
    assert_eq!(r.skip(1), None);
    // a failed read must not consume
    let mut r = Reader::new(&[1, 2, 3]);
    assert_eq!(r.u32(), None);
    assert_eq!(r.remaining(), 3);
    assert_eq!(r.u16(), Some(0x0201));
    // length prefix says 5, only 1 byte follows
    assert_eq!(Reader::new(&[5, 0, b'a']).str_u16(), None);
    assert_eq!(Reader::new(&[0]).str_u8(), Some(""));
    assert_eq!(Reader::new(&[0, 0]).str_u16(), Some(""));
}

#[test]
fn lossy_replaces_invalid_utf8() {
    let s = Reader::new(&[2, 0, 0xFF, b'a']).string_u16_lossy().unwrap();
    assert_eq!(s, "\u{FFFD}a");
}

#[test]
fn finite_reads_sanitise() {
    let mut w = Writer::new();
    w.put_f32_le(f32::NAN);
    w.put_f64_le(f64::INFINITY);
    w.put_vec2(f32::NEG_INFINITY, 2.0);
    let mut r = Reader::new(&w);
    assert_eq!(r.f32_finite(), Some(0.0));
    assert_eq!(r.f64_finite(), Some(0.0));
    assert_eq!(r.vec2(), Some([0.0, 2.0]));
}

#[test]
fn bool_is_nonzero_and_scalar_bool() {
    assert_eq!(Reader::new(&[7]).bool(), Some(true));
    assert_eq!(Reader::new(&[0]).bool(), Some(false));
    let mut w = Writer::new();
    w.put_scalar(Scalar::Bool, 0.5);
    w.put_scalar(Scalar::Bool, 0.0);
    assert_eq!(&w[..], [1, 0]);
    assert_eq!(Scalar::Bool.read_f64(&mut Reader::new(&[9])), Some(1.0));
}

#[test]
fn count_and_bytes_at_u16_bounds() {
    let mut w = Writer::new();
    assert_eq!(w.put_count_u16(COUNT_U16_MAX), COUNT_U16_MAX);
    assert_eq!(w.put_count_u16(COUNT_U16_MAX + 1), COUNT_U16_MAX);
    assert_eq!(w.put_count_u16(0), 0);
    assert_eq!(&w[..], [0xFF, 0xFF, 0xFF, 0xFF, 0, 0]);
}

#[test]
fn writes_into_fixed_slice_bufmut() {
    let mut buf = [0u8; 4];
    let mut s: &mut [u8] = &mut buf;
    s.put_str_u8("ab");
    assert_eq!(buf, [2, b'a', b'b', 0]);
}

#[test]
fn scalar_tables_agree() {
    for s in Scalar::ALL {
        assert_eq!(s.is_float(), matches!(s, Scalar::F32 | Scalar::F64));
        assert_eq!(s.int_range().is_none(), s.is_float() || s == Scalar::Bool);
        let want = match s {
            Scalar::Bool => "boolean",
            Scalar::I64 | Scalar::U64 => "bigint",
            _ => "number",
        };
        assert_eq!(s.ts(), want);
    }
}

#[test]
fn fuzz_reader_never_panics() {
    bolero::check!().with_type::<(Vec<u8>, usize)>().for_each(|(data, n)| {
        let mut r = Reader::new(data);
        let _ = r.str_u8();
        let _ = r.str_u16();
        let _ = r.string_u16_lossy();
        let _ = r.vec3();
        let _ = r.f64_finite();
        let _ = r.bytes(*n);
        let _ = r.skip(*n);
        for s in Scalar::ALL {
            let mut r = Reader::new(data);
            let before = r.remaining();
            match s.read_f64(&mut r) {
                Some(_) => assert_eq!(before - r.remaining(), s.size()),
                None => assert_eq!(r.remaining(), before),
            }
        }
    });
}

#[test]
fn fuzz_string_writers_always_well_formed() {
    bolero::check!().with_type::<(String, Vec<u8>)>().for_each(|(s, b)| {
        let mut w = Writer::new();
        w.put_str_u8(s);
        w.put_str_u16(s);
        w.put_bytes_u16(b);
        let mut r = Reader::new(&w);
        let a = r.str_u8().unwrap();
        let c = r.str_u16().unwrap();
        assert!(s.starts_with(a) && s.starts_with(c));
        let n = r.u16().unwrap() as usize;
        assert_eq!(r.bytes(n), Some(&b[..b.len().min(COUNT_U16_MAX)]));
        assert!(r.is_empty());
    });
}
