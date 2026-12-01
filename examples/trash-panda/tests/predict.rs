//! The cyg prediction ABI over the sim: `PredictState` field order, `PredictInput` wire decode,
//! `PredictWorld` snapshot round-trip, and `predict_step_fn` ≡ `step_player` (+ f32 rounding).

use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};
use trash_panda::sim::predict::*;
use trash_panda::sim::step::*;

#[test]
fn predict_state_has_the_27_sim_fields_in_order() {
    assert_eq!(PlayerMotion::FIELDS.len(), 27);
    assert_eq!(&PlayerMotion::FIELDS[..9], &["x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh"]);
    assert_eq!(&PlayerMotion::FIELDS[23..], &["zoomies", "charge", "coyote", "stench"]);
    assert_eq!(PlayerMotion::ANGLES, &["yaw", "lyaw"], "the module declares its own facings");
    let r = PlayerMotion { x: 1.0, y: 2.0, z: 3.0, mode: 4, ammo4: 9, stench: 7, grounded: true, veh: -1, ..Default::default() };
    let mut buf = [0.0f32; 27];
    r.store(&mut buf);
    assert_eq!(PlayerMotion::load(&buf), r, "ints, bools and f64 ride f32 slots losslessly");
    assert_eq!(buf[8], -1.0, "veh");
    assert_eq!(buf[15], 1.0, "grounded");
    // a hostile slot is 0, never a wild int
    let mut bad = buf;
    bad[7] = f32::NAN;
    assert_eq!(PlayerMotion::load(&bad).mode, 0);
}

#[test]
fn predict_input_decodes_the_frame() {
    // [variant 0][mx][mz][throttle][steer][aim f32][pitch i16][buttons][weapon]
    let mut b = vec![0u8, 100u8, (-50i8) as u8, 0, 0];
    b.extend_from_slice(&1.25f32.to_le_bytes());
    b.extend_from_slice(&(-300i16).to_le_bytes());
    b.push(button::FIRE | button::JUMP);
    b.push(3);
    let c = <Cmd as PredictInput>::decode(&b).expect("decodes");
    let i = c.to_input();
    assert_eq!((i.mx, i.mz, i.aim, i.pitch, i.fire, i.jump, i.use_, i.weapon), (100.0, -50.0, 1.25, -300.0, true, true, false, 3));
    assert!(<Cmd as PredictInput>::decode(&b[..5]).is_none(), "truncated frame is skipped");
}

#[test]
fn predict_world_round_trips() {
    let w = World {
        server_time: 1234.5,
        hp_full: 1,
        flooded: 0,
        frozen: 1,
        cars: vec![WorldCar { id: 7, kind: 1, flags: 1, x: 3.0, z: -4.0, yaw: 0.5, half_w: 1.0, half_l: 2.1, roof: 1.5, ..Default::default() }],
        pickups: vec![WorldPickup { id: 41, kind: 5, flags: 0, x: 1.0, y: 0.0, z: 2.0 }],
        blocked_bins: vec![3, 9],
        poles_down: vec![12],
        open_manholes: vec![0, 4],
        npcs: vec![WorldNpc { key: 5, x: 1.5, y: 0.0, z: -2.5 }],
    };
    assert_eq!(<World as PredictWorld>::decode(&w.encode()), Some(w.clone()));
    assert_eq!(<World as PredictWorld>::decode(&[]), Some(World::default()), "empty_ok");
    assert!(<World as PredictWorld>::decode(&w.encode()[..5]).is_none());
    assert!(World::schema_json().contains("cars"));
}

#[test]
fn predict_step_equals_step_player() {
    with_town(|town| {
        let open = town.city.spawns[5];
        let mut r = PlayerMotion { x: f64::from(open.x as f32), z: f64::from(open.z as f32), grounded: true, veh: -1, ..Default::default() };
        let mut p = r;
        let world = World { server_time: 20_000.0, ..Default::default() };
        let cmd = Cmd::Frame { mx: 100, mz: -40, throttle: 0, steer: 0, aim: 0.7, pitch: 0, buttons: button::SPRINT | button::JUMP, weapon: 0 };
        for k in 0..90 {
            predict_step_fn(&mut r, &cmd, &world);
            let mut ctx = SimCtx::new(1.0 / 30.0, world.server_time);
            step_player(town, &mut ctx, &mut p, &cmd.to_input(), &world);
            // the browser's way: through the f32 slots
            let (mut a, mut b) = ([0.0f32; 27], [0.0f32; 27]);
            r.store(&mut a);
            p.store(&mut b);
            assert_eq!(a, b, "step {k}");
        }
        assert!(r.x != f64::from(open.x as f32), "it moved");
    });
}

#[test]
fn a_frozen_world_holds_the_raccoon_like_the_servers_pre_go_step() {
    // The server steps inputs that arrive before GO with `ctx.frozen`; a prediction that slid anyway
    // rubber-banded by one step per tick through every 5 s countdown.
    with_town(|town| {
        let open = town.city.spawns[5];
        let start = PlayerMotion { x: f64::from(open.x as f32), z: f64::from(open.z as f32), grounded: true, veh: -1, ..Default::default() };
        let run = Cmd::Frame { mx: 100, mz: 0, throttle: 0, steer: 0, aim: 1.5, pitch: 0, buttons: button::SPRINT, weapon: 0 };
        let (mut frozen, mut free) = (start, start);
        for _ in 0..30 {
            predict_step_fn(&mut frozen, &run, &World { frozen: 1, ..Default::default() });
            predict_step_fn(&mut free, &run, &World::default());
        }
        assert_eq!((frozen.x, frozen.z), (start.x, start.z), "frozen: she stays put");
        assert!((free.x - start.x).hypot(free.z - start.z) > 3.0, "unfrozen: she ran");
    });
}

#[test]
fn predict_world_loot_is_grabbed_and_a_full_stomach_leaves_snacks() {
    with_town(|town| {
        let open = town.city.spawns[5];
        let start = PlayerMotion { x: f64::from(open.x as f32), z: f64::from(open.z as f32), grounded: true, veh: -1, ..Default::default() };
        let can = |kind: u8| WorldPickup { id: 9, kind, flags: 0, x: open.x as f32, y: 0.0, z: open.z as f32 };
        let idle = Cmd::Frame { mx: 0, mz: 0, throttle: 0, steer: 0, aim: 0.0, pitch: 0, buttons: 0, weapon: 0 };

        // a pistol can: ammo (and the gun) come with the step
        let mut r = start;
        predict_step_fn(&mut r, &idle, &World { pickups: vec![can(1)], ..Default::default() });
        assert!(r.ammo1 > 0, "pistol ammo {}", r.ammo1);

        // a snack (kind 5) is only grabbed when hurt: nothing in the 27 fields changes either way, but the
        // world getter is consulted: hp_full makes `pickup()` skip it
        let w = World { pickups: vec![can(5)], hp_full: 1, ..Default::default() };
        assert!(w.pickup(start.x, 0.0, start.z).is_none());
        let w = World { pickups: vec![can(5)], hp_full: 0, ..Default::default() };
        assert_eq!(w.pickup(start.x, 0.0, start.z).map(|p| p.id), Some(9));
    });
}

#[test]
fn predict_world_dynamic_town_facts_filter_the_static_one() {
    with_town(|town| {
        let b = town.city.bins[0];
        let (x, y, z) = (b.x, 0.0, b.z);
        let open = World::default();
        let i = open.bin(x, y, z);
        assert!(i >= 0, "a free can is in reach next to it");
        let lid_off = World { blocked_bins: vec![i as u16], ..Default::default() };
        assert_eq!(lid_off.bin(x, y, z), -1, "lid off / occupied: not for us");

        let mut standing = smallvec::SmallVec::<[u32; 8]>::new();
        open.poles(0.0, 0.0, 400.0, &mut standing);
        assert!(!standing.is_empty());
        let down = World { poles_down: vec![standing[0] as u16], ..Default::default() };
        let mut after = smallvec::SmallVec::<[u32; 8]>::new();
        down.poles(0.0, 0.0, 400.0, &mut after);
        assert!(!after.contains(&standing[0]), "a knocked-over post no longer stands");

        let m = &town.sewer.manholes[0];
        let seen = open.manhole(m.x, m.z, 1.2).expect("a manhole under her");
        assert!(!seen.open);
        let lid = World { open_manholes: vec![seen.i as u16], ..Default::default() };
        assert!(lid.manhole(m.x, m.z, 1.2).unwrap().open);
        let flooded = World { flooded: 1, ..Default::default() };
        assert!(flooded.manhole(m.x, m.z, 1.2).is_none());
    });
}

/// A car that drove into a townsperson in its world slows and spins like the server's does, names who it ran
/// over in its events, and with that person gone from the next world, doesn't hit them again.
#[test]
fn a_predicted_car_runs_over_a_person_once() {
    with_town(|town| {
        let spot = town.city.spawns[5];
        let (x0, z0) = (spot.x, spot.z);
        let car = PlayerMotion { x: x0, z: z0, yaw: f64::from(std::f32::consts::FRAC_PI_2), vx: 12.0, mode: 1, veh: 3, grounded: true, ..Default::default() };
        let cmd = Cmd::Frame { mx: 0, mz: 0, throttle: 100, steer: 0, aim: 0.0, pitch: 0, buttons: 0, weapon: 0 };
        let cars = vec![WorldCar { id: 3, kind: 0, flags: 1, x: x0 as f32, z: z0 as f32, yaw: std::f32::consts::FRAC_PI_2, vx: 12.0, half_w: 1.0, half_l: 2.2, roof: 1.5, ..Default::default() }];
        let with = World { server_time: 20_000.0, cars: cars.clone(), npcs: vec![WorldNpc { key: 9, x: (x0 + 2.6) as f32, y: 0.0, z: z0 as f32 }], ..Default::default() };
        let without = World { server_time: 20_000.0, cars, ..Default::default() };
        let (mut hit, mut clear) = (car, car);
        predict_step_fn(&mut hit, &cmd, &with);
        let events = events_bytes();
        predict_step_fn(&mut clear, &cmd, &without);
        assert_eq!(events[0], 0, "no lamp post");
        assert_eq!(events[1], 1, "one person run over");
        assert_eq!(u32::from_le_bytes(events[2..6].try_into().unwrap()), 9, "named by their key");
        assert!(hit.vx < clear.vx - 1.0, "it slowed: {} vs {}", hit.vx, clear.vx);
        assert_eq!(&events_bytes()[..2], &[0, 0], "the step that hit nobody says so (the events are the newest step's)");
    });
}
