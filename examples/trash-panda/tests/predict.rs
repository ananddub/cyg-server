//! The cyg prediction ABI over the sim: `PredictState` field order, `PredictInput` wire decode,
//! `PredictWorld` snapshot round-trip, and `predict_step_fn` ≡ `step_player` (+ f32 rounding).

use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};
use trash_panda_sim::predict::*;
use trash_panda_sim::sim::*;

#[test]
fn predict_state_has_the_27_sim_fields_in_order() {
    assert_eq!(Raccoon::FIELDS.len(), 27);
    assert_eq!(&Raccoon::FIELDS[..9], &["x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh"]);
    assert_eq!(&Raccoon::FIELDS[23..], &["zoomies", "charge", "coyote", "stench"]);
    let r = Raccoon { x: 1.0, y: 2.0, z: 3.0, mode: 4.0, ammo4: 9.0, stench: 7.0, ..Default::default() };
    let mut buf = [0.0f32; 27];
    r.store(&mut buf);
    assert_eq!(Raccoon::load(&buf), r);
    assert_eq!(Raccoon::from_player(&r.to_player()), r);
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
        cars: vec![WorldCar { id: 7, kind: 1, flags: 1, x: 3.0, z: -4.0, yaw: 0.5, half_w: 1.0, half_l: 2.1, roof: 1.5, ..Default::default() }],
        pickups: vec![WorldPickup { id: 41, kind: 5, flags: 0, x: 1.0, y: 0.0, z: 2.0 }],
        blocked_bins: vec![3, 9],
        poles_down: vec![12],
        open_manholes: vec![0, 4],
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
        let mut r = Raccoon { x: open.x as f32, z: open.z as f32, grounded: 1.0, veh: -1.0, ..Default::default() };
        let mut p = r.to_player();
        let world = World { server_time: 20_000.0, ..Default::default() };
        let cmd = Cmd::Frame { mx: 100, mz: -40, throttle: 0, steer: 0, aim: 0.7, pitch: 0, buttons: button::SPRINT | button::JUMP, weapon: 0 };
        for k in 0..90 {
            predict_step_fn(&mut r, &cmd, &world);
            let mut ctx = SimCtx::new(1.0 / 30.0, world.server_time);
            step_player(town, &mut ctx, &mut p, &cmd.to_input(), &world);
            assert_eq!(r, Raccoon::from_player(&p), "step {k}");
        }
        assert!(r.x != open.x as f32, "it moved");
    });
}

#[test]
fn predict_world_loot_is_grabbed_and_a_full_stomach_leaves_snacks() {
    with_town(|town| {
        let open = town.city.spawns[5];
        let start = Raccoon { x: open.x as f32, z: open.z as f32, grounded: 1.0, veh: -1.0, ..Default::default() };
        let can = |kind: u8| WorldPickup { id: 9, kind, flags: 0, x: open.x as f32, y: 0.0, z: open.z as f32 };
        let idle = Cmd::Frame { mx: 0, mz: 0, throttle: 0, steer: 0, aim: 0.0, pitch: 0, buttons: 0, weapon: 0 };

        // a pistol can: ammo (and the gun) come with the step
        let mut r = start;
        predict_step_fn(&mut r, &idle, &World { pickups: vec![can(1)], ..Default::default() });
        assert!(r.ammo1 > 0.0, "pistol ammo {}", r.ammo1);

        // a snack (kind 5) is only grabbed when hurt: nothing in the 27 fields changes either way, but the
        // world getter is consulted: hp_full makes `pickup()` skip it
        let w = World { pickups: vec![can(5)], hp_full: 1, ..Default::default() };
        assert!(w.pickup(f64::from(start.x), 0.0, f64::from(start.z)).is_none());
        let w = World { pickups: vec![can(5)], hp_full: 0, ..Default::default() };
        assert_eq!(w.pickup(f64::from(start.x), 0.0, f64::from(start.z)).map(|p| p.id), Some(9));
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
