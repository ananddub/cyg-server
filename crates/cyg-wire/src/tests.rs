use alloc::vec;
use alloc::vec::Vec;

use super::*;

#[test]
fn scalar_table_is_consistent() {
    for s in Scalar::ALL {
        assert_eq!(Scalar::from_name(s.name()), Some(s));
    }
    assert_eq!(Scalar::from_name("vec2"), None);
    assert_eq!(Scalar::U16.size(), 2);
    assert_eq!(Scalar::Bool.ts(), "boolean");
    assert_eq!(Scalar::F64.ts(), "number");
    // exact beyond 2^53 only as a bigint
    assert_eq!(Scalar::I64.ts(), "bigint");
    assert_eq!(Scalar::U64.ts(), "bigint");
}

#[test]
fn scalars_are_little_endian() {
    let mut w = Writer::new();
    w.put_num(0x0102u16);
    w.put_num(-2i32);
    w.put_num(1.5f32);
    w.put_bool(true);
    assert_eq!(
        w.as_slice(),
        [0x02, 0x01, 0xFE, 0xFF, 0xFF, 0xFF, 0, 0, 0xC0, 0x3F, 1]
    );
    let mut r = Reader::new(w.as_slice());
    assert_eq!(r.num::<u16>(), Some(0x0102));
    assert_eq!(r.num::<i32>(), Some(-2));
    assert_eq!(r.num::<f32>(), Some(1.5));
    assert_eq!(r.bool(), Some(true));
    assert!(r.is_empty());
    assert_eq!(r.u8(), None);
}

#[test]
fn strings_cut_on_char_boundary() {
    let mut out = Vec::new();
    let s = "é".repeat(200); // 400 bytes
    out.put_str_u8(&s);
    assert_eq!(out[0], 254); // 255 would split a 2-byte char
    assert_eq!(Reader::new(&out).str_u8().map(str::len), Some(254));
    let mut out = Vec::new();
    out.put_str_u16("hi");
    assert_eq!(out, vec![2, 0, b'h', b'i']);
    assert_eq!(Reader::new(&out).str_u16(), Some("hi"));
    assert_eq!(Reader::new(&[3, b'a']).str_u8(), None);
    assert_eq!(Reader::new(&[1, 0xFF]).str_u8(), None);
}

#[test]
fn count_is_capped() {
    let mut out = Vec::new();
    assert_eq!(out.put_count_u16(70_000), 65_535);
    assert_eq!(out, vec![0xFF, 0xFF]);
}

#[test]
fn vec_reads_sanitise_non_finite() {
    let mut out = Vec::new();
    out.put_vec3(1.0, f32::NAN, f32::INFINITY);
    assert_eq!(Reader::new(&out).vec3(), Some([1.0, 0.0, 0.0]));
    assert_eq!(Reader::new(&out[..11]).vec3(), None);
}

#[test]
fn put_int_range_checks() {
    let mut out = Vec::new();
    assert!(out.put_int_checked(Scalar::U16, 0x0102));
    assert!(out.put_int_checked(Scalar::I8, -1));
    assert!(out.put_int_checked(Scalar::U64, u64::MAX.into()));
    assert_eq!(out[..3], [2, 1, 0xFF]);
    let mut bad = Vec::new();
    assert!(!bad.put_int_checked(Scalar::U8, 256));
    assert!(!bad.put_int_checked(Scalar::U8, -1));
    assert!(!bad.put_int_checked(Scalar::I64, i128::from(i64::MAX) + 1));
    assert!(!bad.put_int_checked(Scalar::F32, 1));
    assert!(bad.is_empty());
}

#[test]
fn put_scalar_matches_as_casts_and_read_f64() {
    let mut out = Vec::new();
    for (s, v) in [(Scalar::I8, -3.0), (Scalar::U32, 70000.0), (Scalar::F32, 0.25), (Scalar::Bool, 1.0)] {
        out.put_scalar(s, v);
    }
    let mut r = Reader::new(&out);
    assert_eq!(Scalar::I8.read_f64(&mut r), Some(-3.0));
    assert_eq!(Scalar::U32.read_f64(&mut r), Some(70000.0));
    assert_eq!(Scalar::F32.read_f64(&mut r), Some(0.25));
    assert_eq!(Scalar::Bool.read_f64(&mut r), Some(1.0));
}

#[test]
fn bytes_and_skip() {
    let mut r = Reader::new(&[1, 2, 3]);
    assert_eq!(r.bytes(2), Some(&[1u8, 2][..]));
    assert_eq!(r.skip(2), None);
    assert_eq!(r.rest(), [3]);
}

#[test]
fn named_message_frames_kind_and_payload() {
    let f = named_message(2, b"hi", &[9, 8]);
    assert_eq!(f, [2, 2, 0, b'h', b'i', 9, 8]);
}

#[test]
fn named_message_clamps_an_oversized_kind_to_a_well_formed_frame() {
    let kind = vec![b'k'; COUNT_U16_MAX + 10];
    let f = named_message(2, &kind, &[1, 2, 3]);
    assert_eq!(f.len(), 1 + 2 + COUNT_U16_MAX + 3);
    assert_eq!(u16::from_le_bytes([f[1], f[2]]) as usize, COUNT_U16_MAX);
    assert_eq!(&f[f.len() - 3..], [1, 2, 3], "payload follows the clamped kind");
}

#[test]
fn put_bytes_u16_clamps_length() {
    let mut w = Writer::new();
    w.put_bytes_u16(&vec![7u8; COUNT_U16_MAX + 1]);
    assert_eq!(w.len(), 2 + COUNT_U16_MAX);
    assert_eq!(u16::from_le_bytes([w[0], w[1]]) as usize, COUNT_U16_MAX);
}
