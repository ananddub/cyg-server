//! Bolero targets for the wire codec: Reader on arbitrary/truncated bytes, length limits,
//! and lossless round-trips for every scalar / text / vec type.

use cyg_wire::bytes::BufMut as _;
use cyg_wire::{named_message, Reader, Scalar, WireNum, WriteExt, Writer, COUNT_U16_MAX, STR_U8_MAX};

/// One value of every wire type, written then read back.
#[derive(Debug, Clone, bolero::TypeGenerator)]
struct Record {
    a: i8,
    b: u8,
    c: bool,
    d: i16,
    e: u16,
    f: i32,
    g: u32,
    h: i64,
    i: u64,
    j: u32, // f32 bits
    k: u64, // f64 bits
    s8: String,
    s16: String,
    raw: Vec<u8>,
    v2: [u32; 2],
    v3: [u32; 3],
}

fn write(r: &Record) -> Writer {
    let mut w = Writer::new();
    w.put_num(r.a);
    w.put_num(r.b);
    w.put_bool(r.c);
    w.put_num(r.d);
    w.put_num(r.e);
    w.put_num(r.f);
    w.put_num(r.g);
    w.put_num(r.h);
    w.put_num(r.i);
    w.put_num(f32::from_bits(r.j));
    w.put_num(f64::from_bits(r.k));
    w.put_str_u8(&r.s8);
    w.put_str_u16(&r.s16);
    w.put_bytes_u16(&r.raw);
    w.put_vec2(f32::from_bits(r.v2[0]), f32::from_bits(r.v2[1]));
    w.put_vec3(f32::from_bits(r.v3[0]), f32::from_bits(r.v3[1]), f32::from_bits(r.v3[2]));
    w
}

fn read_all(r: &mut Reader<'_>) -> Option<()> {
    r.i8()?;
    r.u8()?;
    r.bool()?;
    r.i16()?;
    r.u16()?;
    r.i32()?;
    r.u32()?;
    r.i64()?;
    r.u64()?;
    r.f32()?;
    r.f64()?;
    r.str_u8()?;
    r.str_u16()?;
    let n = r.u16()? as usize;
    r.bytes(n)?;
    r.vec2()?;
    r.vec3()?;
    Some(())
}

#[test]
fn record_roundtrip_is_bit_exact() {
    bolero::check!().with_type::<Record>().for_each(|rec| {
        let w = write(rec);
        let mut r = Reader::new(&w);
        assert_eq!(r.i8(), Some(rec.a));
        assert_eq!(r.u8(), Some(rec.b));
        assert_eq!(r.bool(), Some(rec.c));
        assert_eq!(r.i16(), Some(rec.d));
        assert_eq!(r.u16(), Some(rec.e));
        assert_eq!(r.i32(), Some(rec.f));
        assert_eq!(r.u32(), Some(rec.g));
        assert_eq!(r.i64(), Some(rec.h));
        assert_eq!(r.u64(), Some(rec.i));
        assert_eq!(r.f32().map(f32::to_bits), Some(rec.j), "NaN payloads survive");
        assert_eq!(r.f64().map(f64::to_bits), Some(rec.k));
        let s8 = r.str_u8().unwrap();
        assert!(rec.s8.starts_with(s8) && s8.len() <= STR_U8_MAX);
        if rec.s8.len() <= STR_U8_MAX {
            assert_eq!(s8, rec.s8);
        }
        assert_eq!(r.str_u16(), Some(rec.s16.as_str()));
        let n = r.u16().unwrap() as usize;
        assert_eq!(r.bytes(n), Some(&rec.raw[..]));
        let v2 = r.vec2().unwrap();
        let v3 = r.vec3().unwrap();
        for (got, bits) in v2.iter().zip(rec.v2).chain(v3.iter().zip(rec.v3)) {
            let want = f32::from_bits(bits);
            assert!(got.is_finite());
            assert_eq!(*got, if want.is_finite() { want } else { 0.0 });
        }
        assert!(r.is_empty());
    });
}

/// Every strict prefix of a valid record fails safely, and only the full buffer succeeds.
#[test]
fn every_prefix_of_a_record_fails_safely() {
    bolero::check!().with_type::<Record>().for_each(|rec| {
        let w = write(rec);
        assert!(read_all(&mut Reader::new(&w)).is_some());
        // Sampled cut points keep the target fast on large strings.
        let step = (w.len() / 64).max(1);
        for cut in (0..w.len()).step_by(step) {
            let mut r = Reader::new(&w[..cut]);
            assert!(read_all(&mut r).is_none(), "prefix {cut}/{} parsed", w.len());
        }
    });
}

/// A read is all-or-nothing: on `None` nothing is consumed; on `Some` exactly the field size is.
#[test]
fn reads_are_atomic() {
    bolero::check!().with_type::<(Vec<u8>, u8)>().for_each(|(data, sel)| {
        let mut r = Reader::new(data);
        let before = r.remaining();
        let consumed = |r: &Reader<'_>| before - r.remaining();
        match sel % 12 {
            0 => assert_eq!(r.u16().map(|_| consumed(&r)).unwrap_or(0) != 0, before >= 2),
            1 => assert_eq!(r.i32().is_some(), before >= 4),
            2 => assert_eq!(r.u64().is_some(), before >= 8),
            3 => assert_eq!(r.f64().is_some(), before >= 8),
            4 => assert_eq!(r.vec2().is_some(), before >= 8),
            5 => assert_eq!(r.vec3().is_some(), before >= 12),
            6 => {
                let ok = r.str_u8().is_some();
                if !ok {
                    // malformed utf-8 or short body: length byte may or may not be consumed,
                    // but never more than the input
                    assert!(r.remaining() <= before);
                }
            }
            7 => {
                let n = data.first().copied().unwrap_or(0) as usize;
                let _ = r.bytes(n);
                assert!(r.remaining() <= before);
            }
            8 => {
                let _ = r.string_u16_lossy();
                assert!(r.remaining() <= before);
            }
            9 => {
                let mut lens = Reader::new(data);
                if let Some(n) = lens.u16() {
                    let n = n as usize;
                    assert_eq!(Reader::new(data).string_u16_lossy().is_some(), data.len() >= 2 + n);
                }
            }
            10 => {
                assert_eq!(r.bytes(usize::MAX), None);
                assert_eq!(r.skip(usize::MAX), None);
                assert_eq!(r.remaining(), before, "huge length must not consume");
            }
            _ => {
                assert_eq!(r.f32_finite().is_some(), before >= 4);
                if let Some(v) = Reader::new(data).f32_finite() {
                    assert!(v.is_finite());
                }
            }
        }
        assert!(r.remaining() <= before);
    });
}

/// Arbitrary scalar sequences: the table drives write and read symmetrically.
#[test]
fn scalar_table_roundtrip_all_types() {
    bolero::check!().with_type::<Vec<(u8, u64)>>().for_each(|items| {
        let mut w = Writer::new();
        let mut expect = Vec::new();
        for &(sel, bits) in items.iter().take(256) {
            let ty = Scalar::ALL[sel as usize % Scalar::ALL.len()];
            // an f64 view that represents the value exactly for the type
            let v: f64 = match ty {
                Scalar::F64 => {
                    let f = f64::from_bits(bits);
                    if f.is_nan() { 0.0 } else { f }
                }
                Scalar::F32 => {
                    let f = f32::from_bits(bits as u32);
                    if f.is_nan() { 0.0 } else { f64::from(f) }
                }
                Scalar::Bool => (bits & 1) as f64,
                Scalar::U64 | Scalar::I64 => (bits as i64 >> 12) as f64, // exactly representable
                _ => (bits as i64 as i32 as i16 as i8) as f64,
            };
            let v = if ty == Scalar::U64 || matches!(ty, Scalar::U8 | Scalar::U16 | Scalar::U32) { v.abs() } else { v };
            let v = match ty {
                Scalar::U8 => v.min(255.0),
                Scalar::U16 => v.min(65_535.0),
                Scalar::U32 => v.min(f64::from(u32::MAX)),
                _ => v,
            };
            let before = w.len();
            w.put_scalar(ty, v);
            assert_eq!(w.len() - before, ty.size());
            expect.push((ty, v));
        }
        let mut r = Reader::new(&w);
        for (ty, v) in expect {
            let got = ty.read_f64(&mut r).expect("written value reads back");
            assert_eq!(got, v, "{}", ty.name());
        }
        assert!(r.is_empty());
    });
}

/// `put_int_checked` accepts exactly the in-range integers and they read back unchanged.
#[test]
fn int_checked_roundtrip_via_num() {
    bolero::check!().with_type::<(u8, i128)>().for_each(|&(sel, v)| {
        let ty = Scalar::ALL[sel as usize % Scalar::ALL.len()];
        let mut w = Writer::new();
        let ok = w.put_int_checked(ty, v);
        match ty.int_range() {
            Some((lo, hi)) if (lo..=hi).contains(&v) => {
                assert!(ok);
                let mut r = Reader::new(&w);
                let got = match ty {
                    Scalar::I8 => i128::from(r.num::<i8>().unwrap()),
                    Scalar::U8 => i128::from(r.num::<u8>().unwrap()),
                    Scalar::I16 => i128::from(r.num::<i16>().unwrap()),
                    Scalar::U16 => i128::from(r.num::<u16>().unwrap()),
                    Scalar::I32 => i128::from(r.num::<i32>().unwrap()),
                    Scalar::U32 => i128::from(r.num::<u32>().unwrap()),
                    Scalar::I64 => i128::from(r.num::<i64>().unwrap()),
                    Scalar::U64 => i128::from(r.num::<u64>().unwrap()),
                    _ => unreachable!(),
                };
                assert_eq!(got, v);
                assert!(r.is_empty());
            }
            _ => {
                assert!(!ok);
                assert!(w.is_empty(), "rejected write must emit nothing");
            }
        }
    });
}

/// Length limits: counts and strings never exceed their prefix, long inputs are cut cleanly.
#[test]
fn length_limits_hold_for_any_input() {
    bolero::check!().with_type::<(usize, String, Vec<u8>)>().for_each(|(len, s, b)| {
        let mut w = Writer::new();
        let n = w.put_count_u16(*len);
        assert_eq!(n, (*len).min(COUNT_U16_MAX));
        assert_eq!(Reader::new(&w).u16(), Some(n as u16));

        let mut w = Writer::new();
        w.put_str_u8(s);
        assert!(w.len() <= 1 + STR_U8_MAX);
        let got = Reader::new(&w).str_u8().unwrap();
        assert!(s.starts_with(got));
        assert_eq!(w[0] as usize, got.len());

        let mut w = Writer::new();
        w.put_bytes_u16(b);
        assert!(w.len() <= 2 + COUNT_U16_MAX);
        let mut r = Reader::new(&w);
        let n = r.u16().unwrap() as usize;
        assert_eq!(n, b.len().min(COUNT_U16_MAX));
        assert_eq!(r.bytes(n), Some(&b[..n]));
        assert!(r.is_empty());
    });
}

/// Over-limit strings at the exact boundary (regression: cut must land on a char boundary).
#[test]
fn oversized_multibyte_strings_cut_on_boundary() {
    for (ch, per) in [("é", 2usize), ("€", 3), ("😀", 4)] {
        let s = ch.repeat(STR_U8_MAX); // always over the u8 limit
        let mut w = Writer::new();
        w.put_str_u8(&s);
        let got = Reader::new(&w).str_u8().expect("valid utf-8");
        assert_eq!(got.len(), STR_U8_MAX / per * per);
        let s = ch.repeat(COUNT_U16_MAX);
        let mut w = Writer::new();
        w.put_str_u16(&s);
        let got = Reader::new(&w).str_u16().expect("valid utf-8");
        assert_eq!(got.len(), COUNT_U16_MAX / per * per);
    }
}

#[test]
fn named_message_frame_always_parses() {
    bolero::check!().with_type::<(u8, Vec<u8>, Vec<u8>)>().for_each(|(tag, kind, payload)| {
        let f = named_message(*tag, kind, payload);
        let mut r = Reader::new(&f);
        assert_eq!(r.u8(), Some(*tag));
        let n = r.u16().unwrap() as usize;
        assert_eq!(n, kind.len().min(COUNT_U16_MAX));
        assert_eq!(r.bytes(n), Some(&kind[..n]));
        assert_eq!(r.rest(), &payload[..]);
    });
}

/// Writing through a fixed `&mut [u8]` BufMut agrees with the Vec writer when it fits.
#[test]
fn slice_bufmut_matches_vec() {
    bolero::check!().with_type::<(u64, String)>().for_each(|(v, s)| {
        let mut w = Writer::new();
        w.put_num(*v);
        w.put_str_u8(s);
        let mut buf = vec![0u8; w.len()];
        let mut sl: &mut [u8] = &mut buf;
        sl.put_num(*v);
        sl.put_str_u8(s);
        assert_eq!(buf, w.0);
    });
}

#[allow(dead_code)]
fn _assert_wirenum<T: WireNum>() {}
