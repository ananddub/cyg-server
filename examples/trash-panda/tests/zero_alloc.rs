//! dhat: the hot `step_player` path does not allocate. One `#[test]` only (dhat counts every thread).
//! A warm-up step per mode runs first (town load, lazy statics); then a profile is taken around a
//! few thousand steps in every mode and the block count must not move.

use smallvec::SmallVec;
use trash_panda::sim::consts::*;
use trash_panda::sim::step::*;
use trash_panda::sim::train::{car_local_z, train_car_pose, train_u, CarPose};
use trash_panda::sim::Town;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

struct World {
    cars: [SeenCar; 2],
}

impl WorldView for World {
    fn cars(&self, x: f64, z: f64, r: f64, f: &mut impl FnMut(&SeenCar)) {
        for c in &self.cars {
            if (c.pose.x - x).powi(2) + (c.pose.z - z).powi(2) <= r * r {
                f(c);
            }
        }
    }
    fn car(&self, id: i32) -> Option<SeenCar> {
        self.cars.iter().find(|c| c.id == id).copied()
    }
    fn car_kind(&self, id: i32) -> usize {
        self.cars.iter().find(|c| c.id == id).map_or(0, |c| c.kind)
    }
    fn pickup(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        None
    }
    fn bin(&self, x: f64, _: f64, _: f64) -> i32 {
        if x > 1000.0 { 0 } else { -1 }
    }
    fn poles(&self, _: f64, _: f64, _: f64, out: &mut SmallVec<[u32; 8]>) {
        out.push(10);
        out.push(11);
    }
    fn npcs(&self, x: f64, z: f64, _: f64, _: f64, out: &mut SmallVec<[SeenNpc; 8]>) {
        out.push(SeenNpc { key: 2, x: x + 3.0, y: 0.0, z });
        out.push(SeenNpc { key: 1, x: x + 5.0, y: 0.0, z });
    }
    fn manhole(&self, _: f64, _: f64, _: f64) -> Option<SeenManhole> {
        Some(SeenManhole { i: 4, open: false })
    }
    fn snatch(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        None
    }
}

fn car(id: i32, kind: usize, x: f64, z: f64) -> SeenCar {
    let t = &CAR_TYPES[kind];
    SeenCar { pose: CarPose { x, z, yaw: 0.0, vx: 0.0, vz: 0.0, half_l: t.half_l, half_w: t.half_w, roof: t.roof }, id, kind, driven: false, wreck: false }
}

#[test]
fn step_player_hot_path_allocates_nothing() {
    let town = Town::load();
    let open = town.city.spawns[5];
    let world = World { cars: [car(7, 0, open.x, open.z), car(8, 1, open.x + 6.0, open.z + 2.0)] };
    let mut t0 = CarPose::default();
    train_car_pose(1, 10_000.0, &mut t0);
    let m = &town.sewer.manholes[4];
    let zoom_wall = town.city.boxes.iter().find(|b| b.rot.is_none() && b.base.is_none() && b.top >= 6.0 && b.max_x - b.min_x >= 8.0).unwrap();

    // (label, initial player, input generator)
    type Gen = fn(u32) -> InputLike;
    let wiggle: Gen = |i| InputLike {
        mx: f64::from((i * 37 % 201) as i32 - 100),
        mz: f64::from((i * 91 % 201) as i32 - 100),
        throttle: f64::from((i * 13 % 201) as i32 - 100),
        steer: f64::from((i * 53 % 201) as i32 - 100),
        aim: f64::from(i) * 0.37,
        fire: i % 5 == 0,
        jump: i % 17 == 0,
        sprint: i % 3 == 0,
        use_: i % 41 == 40,
        nade: i % 29 < 20,
        weapon: (i % 5) as i32,
        pitch: f64::from(i % 2000) - 1000.0,
    };
    let base = PlayerMotion { x: open.x, z: open.z, grounded: true, veh: -1, ammo1: 50, ammo2: 50, ammo3: 50, ammo4: 50, ..Default::default() };
    let cases: Vec<(&str, PlayerMotion)> = vec![
        ("foot", base),
        ("foot-zoomies-wall", PlayerMotion { x: zoom_wall.min_x - 4.0, z: (zoom_wall.min_z + zoom_wall.max_z) / 2.0, zoomies: 2000, ..base }),
        ("knocked", PlayerMotion { mode: mode::KNOCKED, timer: 50, vx: 8.0, vy: 5.0, grounded: false, ..base }),
        ("driving", PlayerMotion { mode: mode::DRIVING, veh: 7, vz: 8.0, ..base }),
        ("roof", PlayerMotion { mode: mode::ROOF, veh: 7, ly: CAR_TYPES[0].roof, ..base }),
        ("train", PlayerMotion { x: t0.x, z: t0.z, mode: mode::TRAIN, veh: 1, ly: TRAIN_ROOF, lz: train_u(1, 0.0) + 0.0 * car_local_z(1, 0.0), ..base }),
        ("hidden", PlayerMotion { mode: mode::HIDDEN, veh: 3, ..base }),
        ("sewer", PlayerMotion { x: m.x, z: m.z, mode: mode::SEWER, veh: m.edge as i32, lx: m.s, lz: 4.0, ..base }),
        ("gull", PlayerMotion { y: 10.0, mode: mode::GULL, grounded: false, ..base }),
    ];
    // warm every mode up (first-touch lazies, SmallVec inline, stacks) before profiling
    for (_, p0) in &cases {
        let mut p = *p0;
        let mut ctx = SimCtx::new(1.0 / 30.0, 10_000.0);
        for i in 0..50 {
            step_player(&town, &mut ctx, &mut p, &wiggle(i), &world);
        }
    }

    let _profiler = dhat::Profiler::builder().testing().build();
    let before = dhat::HeapStats::get();
    let mut total = 0u32;
    let mut events = 0u32;
    for (label, p0) in &cases {
        let mut p = *p0;
        let mut ctx = SimCtx::new(1.0 / 30.0, 10_000.0);
        for i in 0..2000u32 {
            ctx.time = 10_000.0 + f64::from(i) * 33.0;
            // (refresh the mode now and then so every mode keeps being exercised)
            if i % 250 == 0 {
                p = *p0;
            }
            events |= step_player(&town, &mut ctx, &mut p, &wiggle(i), &world);
            total += 1;
            assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite(), "{label}: {p:?}");
        }
    }
    let after = dhat::HeapStats::get();
    println!("{total} steps, events seen {events:#x}, blocks allocated during: {}", after.total_blocks - before.total_blocks);
    dhat::assert_eq!(after.total_blocks, before.total_blocks, "step_player allocated on the heap");
    dhat::assert_eq!(after.total_bytes, before.total_bytes);
    assert!(events != 0);
}
