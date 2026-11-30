//! `Vec<T>` fields in `#[derive(CygMessage)]` / `#[derive(CygInput)]`: `u16` count then elements.

use engine_sdk::{CygInput, CygMessage, Vec2, Vec3};
use proptest::prelude::*;

#[derive(CygMessage, Debug, PartialEq, Clone)]
enum Snap {
    Scores { ids: Vec<u32>, names: Vec<String>, pos: Vec<Vec2>, tag: u8 },
    Flags { bits: Vec<bool>, floats: Vec<f64>, v3: Vec<Vec3>, signed: Vec<i16> },
    Empty,
}

#[derive(CygInput, Debug, PartialEq)]
enum Pick {
    Many { ids: Vec<i32>, name: String },
}

/// The bytes `defineMessage` in cyg.js must also produce for the same value.
const GOLDEN_SCORES: &[u8] = &[
    0x00, // variant
    0x02, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, // ids
    0x02, 0x00, 0x01, b'a', 0x02, b'b', b'c', // names
    0x01, 0x00, 0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0x40, // pos
    0x07, // tag
];

fn scores() -> Snap {
    Snap::Scores {
        ids: vec![1, 2],
        names: vec!["a".into(), "bc".into()],
        pos: vec![Vec2::new(1.0, 2.0)],
        tag: 7,
    }
}

#[test]
fn golden_bytes_match_the_js_codec() {
    assert_eq!(scores().encode_bin(), GOLDEN_SCORES);
    assert_eq!(Snap::decode_bin(GOLDEN_SCORES), Some(scores()));
}

#[test]
fn schema_and_typescript_describe_vec_fields() {
    let schema: serde_json::Value = serde_json::from_str(Snap::schema_json()).unwrap();
    assert_eq!(schema[0][1][0], serde_json::json!(["ids", "vec:u32"]));
    assert_eq!(schema[0][1][1], serde_json::json!(["names", "vec:string"]));
    assert_eq!(schema[0][1][2], serde_json::json!(["pos", "vec:vec2"]));
    let ts = Snap::ts_definition();
    assert!(ts.contains("ids: number[]"), "{ts}");
    assert!(ts.contains("names: string[]"), "{ts}");
    assert!(ts.contains("pos: ({ x: number; y: number })[]"), "{ts}");
    assert!(ts.contains("bits: boolean[]"), "{ts}");
}

#[test]
fn empty_lists_are_just_a_zero_count() {
    let m = Snap::Scores { ids: vec![], names: vec![], pos: vec![], tag: 1 };
    assert_eq!(m.encode_bin(), [0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(Snap::decode_bin(&m.encode_bin()), Some(m));
}

#[test]
fn every_strict_prefix_is_rejected() {
    let bin = scores().encode_bin();
    for n in 0..bin.len() {
        assert!(Snap::decode_bin(&bin[..n]).is_none(), "prefix {n}");
    }
}

#[test]
fn a_count_larger_than_the_data_is_rejected_without_allocating() {
    // `ids` claims 65535 u32s but carries none.
    assert_eq!(Snap::decode_bin(&[0, 0xff, 0xff]), None);
    let mut lying = GOLDEN_SCORES.to_vec();
    lying[1] = 0x03; // one more id than there is
    assert_eq!(Snap::decode_bin(&lying), None);
}

#[test]
fn counts_cap_at_u16_max_on_encode() {
    let m = Snap::Flags { bits: vec![true; 70_000], floats: vec![], v3: vec![], signed: vec![] };
    let bin = m.encode_bin();
    assert_eq!(&bin[1..3], &[0xff, 0xff]);
    match Snap::decode_bin(&bin).unwrap() {
        Snap::Flags { bits, .. } => assert_eq!(bits.len(), 65_535),
        other => panic!("{other:?}"),
    }
}

#[test]
fn non_finite_floats_inside_lists_decode_as_zero() {
    let m = Snap::Flags { bits: vec![], floats: vec![f64::NAN, 2.5], v3: vec![], signed: vec![] };
    match Snap::decode_bin(&m.encode_bin()).unwrap() {
        Snap::Flags { floats, .. } => assert_eq!(floats, vec![0.0, 2.5]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn json_event_still_serialises_lists() {
    let json: serde_json::Value = serde_json::from_slice(&scores().encode_event_json()).unwrap();
    assert_eq!(json["ids"], serde_json::json!([1, 2]));
    assert_eq!(json["names"], serde_json::json!(["a", "bc"]));
}

#[test]
fn cyg_input_supports_lists_too() {
    let m = Pick::Many { ids: vec![-1, 5], name: "x".into() };
    assert_eq!(Pick::decode_input(&m.encode_input()), Some(m));
}

proptest! {
    #[test]
    fn any_message_round_trips(
        ids in proptest::collection::vec(any::<u32>(), 0..40),
        names in proptest::collection::vec("[a-zé]{0,20}", 0..10),
        pos in proptest::collection::vec((-1e6f32..1e6, -1e6f32..1e6), 0..10),
        tag in any::<u8>(),
    ) {
        let m = Snap::Scores {
            ids, names, tag,
            pos: pos.into_iter().map(|(x, y)| Vec2::new(x, y)).collect(),
        };
        prop_assert_eq!(Snap::decode_bin(&m.encode_bin()), Some(m));
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = Snap::decode_bin(&bytes);
        let _ = Pick::decode_input(&bytes);
    }
}

#[test]
fn fuzz_decode_reencodes_stably() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Some(m) = Snap::decode_bin(bytes) {
            let again = Snap::decode_bin(&m.encode_bin()).expect("own encoding decodes");
            assert_eq!(again.encode_bin(), m.encode_bin());
        }
    });
}

/// Generated schema JSON is valid JSON with the exact tags the JS/Web codecs read.
#[test]
fn generated_schema_json_parses_and_keeps_its_shape() {
    let msg: engine_sdk::serde_json::Value =
        engine_sdk::serde_json::from_str(Snap::schema_json()).expect("CygMessage schema is JSON");
    assert_eq!(msg[0][0], "Scores");
    assert_eq!(msg[0][1][2], engine_sdk::serde_json::json!(["pos", "vec:vec2"]));
    assert_eq!(msg[2], engine_sdk::serde_json::json!(["Empty", []]));
    assert_eq!(
        Snap::schema_json(),
        r#"[["Scores",[["ids","vec:u32"],["names","vec:string"],["pos","vec:vec2"],["tag","u8"]]],["Flags",[["bits","vec:bool"],["floats","vec:f64"],["v3","vec:vec3"],["signed","vec:i16"]]],["Empty",[]]]"#
    );

    let inp: engine_sdk::serde_json::Value =
        engine_sdk::serde_json::from_str(Pick::schema_json()).expect("CygInput schema is JSON");
    assert_eq!(inp, engine_sdk::serde_json::json!([["Many", [["ids", "vec:i32"], ["name", "string"]]]]));
    assert!(Pick::ts_definition().starts_with("export type Pick = { type: \"Many\";"));
}
