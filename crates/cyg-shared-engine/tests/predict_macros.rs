//! INTERNAL: the `predict_step` lowering target of the room's `#[predict]` marker, tested directly.
//! The user-facing form is tested in `crates/engine-sdk/tests/predict_marker*.rs`.

use cyg_shared_engine::{PredictInput, PredictState, predict_step};

#[derive(Debug, Default, PartialEq, PredictState)]
struct Hero {
    x: f32,
    y: f32,
    vy: f32,
}

#[derive(Debug, PartialEq, PredictInput)]
enum Action {
    Move { dx: f32, dy: f32 },
    Jump,
    Boost(f32),
}

#[derive(Debug, PartialEq, PredictInput)]
struct StructCmd {
    speed: f32,
}

#[predict_step]
fn step(hero: &mut Hero, action: &Action) {
    match action {
        Action::Move { dx, dy } => {
            hero.x += dx;
            hero.y += dy;
        }
        Action::Jump => hero.vy = 10.0,
        Action::Boost(amt) => hero.x += amt,
    }
}

#[test]
fn derive_predict_state_preserves_field_order() {
    assert_eq!(Hero::FIELDS, &["x", "y", "vy"]);
    let h = Hero::load(&[1.0, 2.0]);
    assert_eq!(h, Hero { x: 1.0, y: 2.0, vy: 0.0 });
    let mut out = [0.0; 4];
    out[3] = 99.0;
    h.store(&mut out);
    assert_eq!(out, [1.0, 2.0, 0.0, 99.0]);
}

#[test]
fn derive_predict_input_decodes_enum_and_struct() {
    let mut move_bytes = vec![0u8];
    move_bytes.extend_from_slice(&3.0f32.to_le_bytes());
    move_bytes.extend_from_slice(&(-1.5f32).to_le_bytes());
    assert_eq!(
        Action::decode(&move_bytes),
        Some(Action::Move { dx: 3.0, dy: -1.5 })
    );
    assert_eq!(Action::decode(&[1u8]), Some(Action::Jump));

    let mut boost_bytes = vec![2u8];
    boost_bytes.extend_from_slice(&5.0f32.to_le_bytes());
    assert_eq!(Action::decode(&boost_bytes), Some(Action::Boost(5.0)));

    // Invalid / truncated / empty commands decode to None.
    assert_eq!(Action::decode(&[]), None);
    assert_eq!(Action::decode(&[9u8]), None);
    assert_eq!(Action::decode(&[0u8, 1, 2]), None);

    let sbytes = 7.5f32.to_le_bytes();
    assert_eq!(StructCmd::decode(&sbytes), Some(StructCmd { speed: 7.5 }));
    assert_eq!(StructCmd::decode(&[]), None);
}

#[test]
fn predict_step_attribute_exports_and_skips_invalid_commands() {
    let vptr = cyg_vals_buf(3);
    let cptr = cyg_cmd_buf(9);
    unsafe {
        std::slice::from_raw_parts_mut(vptr, 3).copy_from_slice(&[1.0, 2.0, 0.0]);
        let mut cmd = [0u8; 9];
        cmd[0] = 0; // Action::Move
        cmd[1..5].copy_from_slice(&2.5f32.to_le_bytes());
        cmd[5..9].copy_from_slice(&(-0.5f32).to_le_bytes());
        std::slice::from_raw_parts_mut(cptr, 9).copy_from_slice(&cmd);
    }
    cyg_predict_step(3, 9, 42);
    let out = unsafe { std::slice::from_raw_parts(vptr, 3) };
    assert_eq!(out, &[3.5, 1.5, 0.0]);

    // Jump (unit variant 1)
    let cptr2 = cyg_cmd_buf(1);
    unsafe { *cptr2 = 1 };
    cyg_predict_step(3, 1, 42);
    let out = unsafe { std::slice::from_raw_parts(vptr, 3) };
    assert_eq!(out, &[3.5, 1.5, 10.0]);

    // Unknown variant leaves state untouched
    unsafe { *cptr2 = 99 };
    cyg_predict_step(3, 1, 42);
    let out = unsafe { std::slice::from_raw_parts(vptr, 3) };
    assert_eq!(out, &[3.5, 1.5, 10.0]);

    // cyg_fields_ptr / cyg_fields_len match Hero::FIELDS
    let fptr = cyg_fields_ptr();
    let flen = cyg_fields_len() as usize;
    let fbytes = unsafe { std::slice::from_raw_parts(fptr, flen) };
    assert_eq!(fbytes, br#"["x","y","vy"]"#);
}

#[derive(Debug, PartialEq, PredictInput)]
enum Shadow {
    // Field names deliberately collide with decoder-internal locals.
    Mixed { x: f32, y: f32, z: f32, len: u8, pos: glam::Vec3, name: String, after: u8 },
}

#[test]
fn derive_predict_input_field_names_do_not_collide_with_internals() {
    let mut b = vec![0u8];
    b.extend_from_slice(&1.0f32.to_le_bytes());
    b.extend_from_slice(&2.0f32.to_le_bytes());
    b.extend_from_slice(&3.0f32.to_le_bytes());
    b.push(7);
    for v in [4.0f32, 5.0, 6.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(2);
    b.extend_from_slice(b"hi");
    b.push(9);
    assert_eq!(
        Shadow::decode(&b),
        Some(Shadow::Mixed {
            x: 1.0, y: 2.0, z: 3.0, len: 7,
            pos: glam::Vec3::new(4.0, 5.0, 6.0),
            name: "hi".into(), after: 9
        })
    );
    // Truncated string / non-finite floats are safe.
    assert_eq!(Shadow::decode(&b[..b.len() - 2]), None);
    let mut nan = b.clone();
    nan[1..5].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(matches!(Shadow::decode(&nan), Some(Shadow::Mixed { x, .. }) if x == 0.0));
}

#[derive(Debug, PartialEq, PredictInput)]
enum Wide {
    Idle,
    All {
        a: i8,
        b: u8,
        c: bool,
        d: i16,
        e: u16,
        f: i32,
        g: u32,
        h: i64,
        i: u64,
        j: f32,
        k: f64,
        l: glam::Vec2,
        m: glam::Vec3,
        n: String,
    },
    Pair(i64, u64),
}

/// Bytes exactly as `#[derive(CygInput)]` / JS `defineMessage` lay them out.
#[test]
fn predict_input_matches_cyg_input_wire_layout_for_every_type() {
    assert_eq!(Wide::decode(&[0]), Some(Wide::Idle));
    let mut b = vec![1u8, 0xff, 200, 1];
    b.extend_from_slice(&(-2i16).to_le_bytes());
    b.extend_from_slice(&65000u16.to_le_bytes());
    b.extend_from_slice(&(-70000i32).to_le_bytes());
    b.extend_from_slice(&4_000_000_000u32.to_le_bytes());
    b.extend_from_slice(&i64::MIN.to_le_bytes());
    b.extend_from_slice(&u64::MAX.to_le_bytes());
    b.extend_from_slice(&1.5f32.to_le_bytes());
    b.extend_from_slice(&(-2.25f64).to_le_bytes());
    for v in [1.0f32, 2.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    for v in [3.0f32, 4.0, 5.0] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(3);
    b.extend_from_slice("é!".as_bytes());
    assert_eq!(
        Wide::decode(&b),
        Some(Wide::All {
            a: -1, b: 200, c: true, d: -2, e: 65000, f: -70000, g: 4_000_000_000,
            h: i64::MIN, i: u64::MAX, j: 1.5, k: -2.25,
            l: glam::Vec2::new(1.0, 2.0), m: glam::Vec3::new(3.0, 4.0, 5.0),
            n: "é!".into(),
        })
    );
    // Every strict prefix is rejected, never a partial command.
    for n in 1..b.len() {
        assert_eq!(Wide::decode(&b[..n]), None, "prefix {n}");
    }
    let mut pair = vec![2u8];
    pair.extend_from_slice(&(-1i64).to_le_bytes());
    pair.extend_from_slice(&7u64.to_le_bytes());
    assert_eq!(Wide::decode(&pair), Some(Wide::Pair(-1, 7)));
    assert_eq!(Wide::decode(&pair[..16]), None);
    assert_eq!(Wide::decode(&[3]), None);
}
