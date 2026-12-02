//! INTERNAL: `#[derive(PredictWorld)]` and the internal `predict_step` lowering target (3-argument
//! form), tested directly because this crate cannot depend on the room macro. The user-facing
//! form, `#[predict]` in a `#[cyg::room]`, is tested in `crates/engine-sdk/tests/predict_marker*.rs`.

use cyg_shared_engine::wasm_step::{
    SCRATCH, WorldReader, WorldValue, alloc_cmd_ptr, alloc_vals_ptr, alloc_world_ptr,
    read_vec, run_typed_world_step,
};
use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
use proptest::prelude::*;

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct Car {
    id: u32,
    x: f32,
    vx: f32,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct Pickup {
    id: u32,
    taken: bool,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct World {
    server_time: f64,
    go_at: f64,
    lap: u8,
    delta: i16,
    #[predict_world(max = 4)]
    cars: Vec<Car>,
    #[predict_world(max = 2)]
    pickups: Vec<Pickup>,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
#[predict_world(empty_ok)]
struct Lenient {
    scale: f32,
}

#[derive(Debug, Default, PartialEq, PredictState)]
struct Hero {
    x: f32,
    score: f32,
}

#[derive(Debug, PartialEq, PredictInput)]
enum Input {
    Run { dt: f32 },
    Grab,
}

/// Runs only after `go_at`; sticks to the nearest car; grabs the first free pickup.
#[predict_step]
fn step(h: &mut Hero, input: &Input, world: &World) {
    match input {
        Input::Run { dt } if world.server_time >= world.go_at => {
            let boost = world.cars.first().map_or(1.0, |c| c.vx);
            h.x += dt * boost;
        }
        Input::Grab => {
            if world.pickups.iter().any(|p| !p.taken) {
                h.score += 1.0;
            }
        }
        _ => {}
    }
}

fn world(server_time: f64, go_at: f64, cars: Vec<Car>, pickups: Vec<Pickup>) -> World {
    World { server_time, go_at, lap: 3, delta: -7, cars, pickups }
}

fn run(vals: &[f32], cmd: &[u8], w: &[u8]) -> Vec<f32> {
    let vp = alloc_vals_ptr(vals.len() as u32);
    let cp = alloc_cmd_ptr(cmd.len() as u32);
    let wp = alloc_world_ptr(w.len() as u32);
    // SAFETY: each scratch buffer was just resized to the length copied into it.
    unsafe {
        std::ptr::copy_nonoverlapping(vals.as_ptr(), vp, vals.len());
        std::ptr::copy_nonoverlapping(cmd.as_ptr(), cp, cmd.len());
        std::ptr::copy_nonoverlapping(w.as_ptr(), wp, w.len());
    }
    run_typed_world_step::<Hero, Input, World>(
        vals.len() as u32,
        cmd.len() as u32,
        w.len() as u32,
        step,
    );
    SCRATCH.with(|c| c.borrow().vals.clone())
}

fn run_cmd(dt: f32) -> Vec<u8> {
    let mut c = vec![0u8];
    c.extend_from_slice(&dt.to_le_bytes());
    c
}

#[test]
fn schema_lists_fields_in_order_with_vec_bounds() {
    let json: serde_json::Value = serde_json::from_str(&World::schema_json()).unwrap();
    let fields = json["fields"].as_array().unwrap();
    let names: Vec<_> = fields.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["server_time", "go_at", "lap", "delta", "cars", "pickups"]);
    assert_eq!(fields[0]["type"], "f64");
    assert_eq!(fields[2]["type"], "u8");
    assert_eq!(fields[4]["type"]["max"], 4);
    assert_eq!(fields[4]["type"]["vec"]["fields"][1]["type"], "f32");
    assert_eq!(fields[5]["type"]["vec"]["fields"][1]["type"], "bool");
}

#[test]
fn schema_version_is_stable_and_tracks_the_layout() {
    assert_eq!(World::schema_version(), World::schema_version());
    assert_ne!(World::schema_version(), Car::schema_version());
    assert_ne!(Car::schema_version(), Pickup::schema_version());
}

#[test]
fn round_trip_exact_bytes() {
    let w = world(
        1234.5,
        1000.0,
        vec![Car { id: 9, x: 1.5, vx: -2.0 }],
        vec![Pickup { id: 1, taken: true }, Pickup { id: 2, taken: false }],
    );
    let bytes = w.encode();
    // f64 + f64 + u8 + i16 + (u16 + 12) + (u16 + 2 * 5)
    assert_eq!(bytes.len(), 8 + 8 + 1 + 2 + 2 + 12 + 2 + 10);
    assert_eq!(&bytes[..8], &1234.5f64.to_le_bytes());
    assert_eq!(World::decode(&bytes), Some(w));
}

#[test]
fn truncation_anywhere_is_none_and_trailing_bytes_are_ignored() {
    let w = world(1.0, 2.0, vec![Car::default(); 3], vec![Pickup::default()]);
    let bytes = w.encode();
    for cut in 0..bytes.len() {
        assert_eq!(World::decode(&bytes[..cut]), None, "cut at {cut}");
    }
    let mut longer = bytes;
    longer.extend_from_slice(&[9, 9, 9]);
    assert_eq!(World::decode(&longer), Some(w));
}

#[test]
fn count_over_max_is_malformed_and_encode_clamps() {
    let w = world(0.0, 0.0, vec![Car::default(); 6], vec![]);
    let decoded = World::decode(&w.encode()).unwrap();
    assert_eq!(decoded.cars.len(), 4, "encode drops what the schema bounds");

    let mut bytes = world(0.0, 0.0, vec![], vec![]).encode();
    // cars count lives right after f64 f64 u8 i16
    bytes[19..21].copy_from_slice(&5u16.to_le_bytes());
    bytes.extend(std::iter::repeat_n(0u8, 5 * 12));
    assert_eq!(World::decode(&bytes), None);
    let mut r = WorldReader::new(&bytes[19..]);
    assert!(read_vec::<Car>(&mut r, 4).is_none());
}

#[test]
fn empty_ok_only_for_opted_in_worlds() {
    assert_eq!(Lenient::decode(&[]), Some(Lenient::default()));
    assert_eq!(World::decode(&[]), None);
    assert_eq!(Lenient::decode(&2.5f32.to_le_bytes()), Some(Lenient { scale: 2.5 }));
}

#[test]
fn step_reads_the_frozen_world() {
    let w = world(1000.0, 500.0, vec![Car { id: 1, x: 0.0, vx: 3.0 }], vec![]);
    assert_eq!(run(&[1.0, 0.0], &run_cmd(2.0), &w.encode()), vec![7.0, 0.0]);

    // Before `go_at` the same command does nothing.
    let early = world(100.0, 500.0, vec![Car { id: 1, x: 0.0, vx: 3.0 }], vec![]);
    assert_eq!(run(&[1.0, 0.0], &run_cmd(2.0), &early.encode()), vec![1.0, 0.0]);

    // Pickup availability decides the grab.
    let free = world(0.0, 0.0, vec![], vec![Pickup { id: 1, taken: false }]);
    let taken = world(0.0, 0.0, vec![], vec![Pickup { id: 1, taken: true }]);
    assert_eq!(run(&[0.0, 0.0], &[1], &free.encode()), vec![0.0, 1.0]);
    assert_eq!(run(&[0.0, 0.0], &[1], &taken.encode()), vec![0.0, 0.0]);
}

#[test]
fn bad_world_or_bad_command_leaves_state_untouched() {
    let good = world(1000.0, 0.0, vec![], vec![]).encode();
    assert_eq!(run(&[5.0, 5.0], &run_cmd(1.0), &[]), vec![5.0, 5.0]);
    assert_eq!(run(&[5.0, 5.0], &run_cmd(1.0), &good[..10]), vec![5.0, 5.0]);
    assert_eq!(run(&[5.0, 5.0], &[9], &good), vec![5.0, 5.0]);
}

#[test]
fn same_world_replays_bit_identically() {
    let w = world(1000.0, 0.0, vec![Car { id: 1, x: 0.0, vx: 1.37 }], vec![]).encode();
    let first = run(&[0.0, 0.0], &run_cmd(0.016), &w);
    for _ in 0..10 {
        assert_eq!(run(&[0.0, 0.0], &run_cmd(0.016), &w), first);
    }
}

#[test]
fn exports_the_world_abi_and_keeps_the_two_argument_entry() {
    // The macro expanded to these `extern "C"` functions.
    let _: extern "C" fn(u32) -> *mut u8 = cyg_world_buf;
    let _: extern "C" fn() -> u32 = cyg_world_schema_version;
    let _: extern "C" fn(u32, u32, u32, i32) = cyg_predict_step_world;
    let _: extern "C" fn(u32, u32, i32) = cyg_predict_step;
    assert_eq!(cyg_world_schema_version(), World::schema_version());
    let len = cyg_world_schema_len() as usize;
    // SAFETY: the pointer/length pair names the schema bytes.
    let schema = unsafe { std::slice::from_raw_parts(cyg_world_schema_ptr(), len) };
    assert_eq!(schema, World::schema_json().as_bytes());

    // Through the exported ABI, as JS drives it.
    let cmd = run_cmd(2.0);
    let w = world(1000.0, 0.0, vec![Car { id: 1, x: 0.0, vx: 2.0 }], vec![]).encode();
    // SAFETY: buffers are resized by the exports before being written.
    unsafe {
        let vp = cyg_vals_buf(2);
        vp.write(1.0);
        vp.add(1).write(0.0);
        std::ptr::copy_nonoverlapping(cmd.as_ptr(), cyg_cmd_buf(cmd.len() as u32), cmd.len());
        std::ptr::copy_nonoverlapping(w.as_ptr(), cyg_world_buf(w.len() as u32), w.len());
        cyg_predict_step_world(2, cmd.len() as u32, w.len() as u32, 0);
        assert_eq!(vp.read(), 5.0);
        // The 2-argument entry has no world, so a strict `World` skips the step.
        cyg_predict_step(2, cmd.len() as u32, 0);
        assert_eq!(vp.read(), 5.0);
    }
}

fn arb_car() -> impl Strategy<Value = Car> {
    (any::<u32>(), -1e6f32..1e6, -1e6f32..1e6).prop_map(|(id, x, vx)| Car { id, x, vx })
}

proptest! {
    #[test]
    fn any_world_round_trips(
        t in -1e9f64..1e9, g in -1e9f64..1e9, lap in any::<u8>(), delta in any::<i16>(),
        cars in proptest::collection::vec(arb_car(), 0..=4),
        pickups in proptest::collection::vec((any::<u32>(), any::<bool>()), 0..=2),
    ) {
        let w = World {
            server_time: t, go_at: g, lap, delta, cars,
            pickups: pickups.into_iter().map(|(id, taken)| Pickup { id, taken }).collect(),
        };
        prop_assert_eq!(World::decode(&w.encode()), Some(w));
    }

    #[test]
    fn replay_equals_a_straight_fold(
        steps in proptest::collection::vec((0.0f32..0.1, 0.5f32..4.0, any::<bool>()), 1..40),
        ack in 0usize..40,
    ) {
        // Each command carries its own frozen world; replaying the pending suffix
        // on the state at `ack` must equal folding everything from the start.
        let cmds: Vec<(Vec<u8>, Vec<u8>)> = steps.iter().map(|(dt, vx, grab)| {
            let w = world(10.0, 0.0, vec![Car { id: 1, x: 0.0, vx: *vx }],
                          vec![Pickup { id: 1, taken: !grab }]);
            let c = if *grab { vec![1u8] } else { run_cmd(*dt) };
            (c, w.encode())
        }).collect();
        let mut full = vec![0.0f32, 0.0];
        let mut at_ack = vec![0.0f32, 0.0];
        let ack = ack.min(cmds.len());
        for (i, (c, w)) in cmds.iter().enumerate() {
            full = run(&full, c, w);
            if i + 1 == ack { at_ack = full.clone(); }
        }
        let mut replayed = if ack == 0 { vec![0.0, 0.0] } else { at_ack };
        for (c, w) in &cmds[ack..] { replayed = run(&replayed, c, w); }
        prop_assert_eq!(full, replayed);
    }
}

#[test]
fn fuzz_decode_never_panics_and_reencodes_stably() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Some(w) = World::decode(bytes) {
            let again = World::decode(&w.encode()).expect("own encoding decodes");
            // NaN-free comparison via bytes.
            assert_eq!(again.encode(), w.encode());
        }
    });
}

#[test]
fn scalar_widths_are_little_endian() {
    let mut out = Vec::new();
    0x0102_0304u32.write(&mut out);
    (-2i64).write(&mut out);
    true.write(&mut out);
    assert_eq!(&out[..4], &[4, 3, 2, 1]);
    assert_eq!(&out[4..12], &(-2i64).to_le_bytes());
    assert_eq!(out[12], 1);
}
