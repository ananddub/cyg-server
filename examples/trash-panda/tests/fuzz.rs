//! Bolero fuzz/property tests for `step_player`: NaN/inf/huge inputs and arbitrary states must never
//! panic (indexing, clamp bounds, casts), and from a sane state a sanitized input must keep every
//! field finite and the raccoon on the map.

use smallvec::SmallVec;
use trash_panda::sim::consts::*;
use trash_panda::sim::step::*;
use trash_panda::sim::town::Town;
use trash_panda::sim::train::CarPose;

thread_local! {
    static TOWN: Town = Town::load();
}

#[derive(Debug, bolero::TypeGenerator)]
struct RawInput {
    sticks: [f64; 4],
    aim: f64,
    pitch: f64,
    buttons: u8,
    weapon: i32,
}

#[derive(Debug, bolero::TypeGenerator)]
struct Case {
    /// The 27 sim fields as arbitrary f32 (NaN, ±inf, subnormals and all).
    state: [f32; 27],
    inputs: [RawInput; 6],
    time: u32,
    frozen: bool,
    car: [f32; 6],
    car_kind: u8,
}

struct FuzzWorld {
    car: SeenCar,
}

impl WorldView for FuzzWorld {
    fn cars(&self, _: f64, _: f64, _: f64, f: &mut impl FnMut(&SeenCar)) {
        f(&self.car);
    }
    fn car(&self, id: i32) -> Option<SeenCar> {
        (id == self.car.id).then_some(self.car)
    }
    fn car_kind(&self, _: i32) -> usize {
        self.car.kind
    }
    fn pickup(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        Some(SeenPickup { id: 1, kind: 3 })
    }
    fn bin(&self, _: f64, _: f64, _: f64) -> i32 {
        3
    }
    fn poles(&self, _: f64, _: f64, _: f64, out: &mut SmallVec<[u32; 8]>) {
        out.push(2);
        out.push(u32::MAX);
    }
    fn npcs(&self, x: f64, z: f64, _: f64, _: f64, out: &mut SmallVec<[SeenNpc; 8]>) {
        out.push(SeenNpc { key: 1, x: x + 2.0, y: 0.0, z });
        out.push(SeenNpc { key: 0, x, y: f64::NAN, z });
    }
    fn manhole(&self, _: f64, _: f64, _: f64) -> Option<SeenManhole> {
        Some(SeenManhole { i: 5, open: true })
    }
    fn snatch(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        Some(SeenPickup { id: 2, kind: 2 })
    }
}

fn input_of(r: &RawInput) -> InputLike {
    InputLike {
        mx: r.sticks[0],
        mz: r.sticks[1],
        throttle: r.sticks[2],
        steer: r.sticks[3],
        aim: r.aim,
        pitch: r.pitch,
        fire: r.buttons & 1 != 0,
        jump: r.buttons & 2 != 0,
        sprint: r.buttons & 4 != 0,
        use_: r.buttons & 8 != 0,
        nade: r.buttons & 16 != 0,
        weapon: r.weapon,
    }
}

fn world_of(c: &Case) -> FuzzWorld {
    let f = |v: f32| f64::from(v);
    let ty = CAR_TYPES[usize::from(c.car_kind) % CAR_TYPES.len()];
    FuzzWorld {
        car: SeenCar {
            pose: CarPose { x: f(c.car[0]), z: f(c.car[1]), yaw: f(c.car[2]), vx: f(c.car[3]), vz: f(c.car[4]), half_l: ty.half_l, half_w: ty.half_w, roof: ty.roof },
            id: c.state[8] as i32,
            kind: usize::from(c.car_kind),
            driven: c.car[5] > 0.0,
            wreck: c.car[5] < -1.0,
        },
    }
}

fn player_of(s: &[f32; 27]) -> PlayerMotion {
    let f = |v: f32| f64::from(v);
    let i = |v: f32| v as i32; // saturating, NaN -> 0: like any wire decode
    PlayerMotion {
        x: f(s[0]), y: f(s[1]), z: f(s[2]), vx: f(s[3]), vy: f(s[4]), vz: f(s[5]), yaw: f(s[6]), mode: i(s[7]), veh: i(s[8]), lx: f(s[9]), ly: f(s[10]),
        lz: f(s[11]), lyaw: f(s[12]), steer: f(s[13]), yaw_rate: f(s[14]), grounded: s[15] > 0.0, weapon: i(s[16]), ammo1: i(s[17]), ammo2: i(s[18]), ammo3: i(s[19]),
        ammo4: i(s[20]), cd: i(s[21]), timer: i(s[22]), zoomies: i(s[23]), charge: i(s[24]), coyote: i(s[25]), stench: i(s[26]),
    }
}

/// Anything goes: arbitrary state, arbitrary (even unsanitized) input. Only "doesn't panic" is asserted.
#[test]
fn step_player_never_panics_on_garbage() {
    TOWN.with(|town| {
        bolero::check!().with_type::<Case>().for_each(|c| {
            let mut p = player_of(&c.state);
            let world = world_of(c);
            let mut ctx = SimCtx::new(1.0 / 30.0, f64::from(c.time));
            ctx.frozen = c.frozen;
            for raw in &c.inputs {
                let _ = step_player(town, &mut ctx, &mut p, &input_of(raw), &world);
                let _ = step_player(town, &mut ctx, &mut p, &input_of(raw).sanitized(), &EmptyWorld);
            }
        });
    });
}

fn finite(p: &PlayerMotion) -> bool {
    [p.x, p.y, p.z, p.vx, p.vy, p.vz, p.yaw, p.lx, p.ly, p.lz, p.lyaw, p.steer, p.yaw_rate].iter().all(|v| v.is_finite())
}

/// From a sane state, a sanitized input (what the server feeds the step) never produces NaN/inf and
/// the raccoon stays on (or just off) the map, whatever garbage the client sent.
#[test]
fn sanitized_input_keeps_state_finite_and_on_the_map() {
    TOWN.with(|town| {
        bolero::check!().with_type::<Case>().for_each(|c| {
            // squash the arbitrary state into a sane box
            let sane = |v: f32, lim: f64| if v.is_finite() { (f64::from(v)).clamp(-lim, lim) } else { 0.0 };
            let mut p = player_of(&c.state);
            p.x = sane(c.state[0], 150.0);
            p.y = sane(c.state[1], 20.0).max(0.0);
            p.z = sane(c.state[2], 150.0);
            for (f, lim) in [(&mut p.vx, 30.0), (&mut p.vy, 30.0), (&mut p.vz, 30.0)] {
                *f = sane(*f as f32, lim);
            }
            p.yaw = sane(c.state[6], 7.0);
            p.mode = [mode::FOOT, mode::FOOT, mode::KNOCKED, mode::DEAD, mode::GULL][(c.state[7].abs() as usize) % 5];
            p.veh = -1;
            p.lx = 0.0;
            p.ly = 0.0;
            p.lz = 0.0;
            p.lyaw = 0.0;
            p.steer = 0.0;
            p.yaw_rate = 0.0;
            p.weapon = p.weapon.clamp(0, 4);
            p.ammo1 = p.ammo1.clamp(0, 999);
            p.ammo2 = p.ammo2.clamp(0, 999);
            p.ammo3 = p.ammo3.clamp(0, 999);
            p.ammo4 = p.ammo4.clamp(0, 99);
            p.cd = p.cd.clamp(0, 100);
            p.timer = p.timer.clamp(0, 100);
            p.zoomies = p.zoomies.clamp(0, 500);
            p.charge = p.charge.clamp(0, 30);
            p.coyote = p.coyote.clamp(0, 4);
            p.stench = p.stench.clamp(0, 1000);
            let mut world = world_of(c);
            // (the town's cars are finite and near the map)
            let c2 = &mut world.car.pose;
            for v in [&mut c2.x, &mut c2.z, &mut c2.vx, &mut c2.vz, &mut c2.yaw] {
                *v = if v.is_finite() { v.clamp(-150.0, 150.0) } else { 0.0 };
            }
            let mut ctx = SimCtx::new(1.0 / 30.0, f64::from(c.time % 1_000_000));
            ctx.frozen = c.frozen;
            for raw in &c.inputs {
                let _ = step_player(town, &mut ctx, &mut p, &input_of(raw).sanitized(), &world);
                assert!(finite(&p), "non-finite state {p:?} after input {raw:?}");
                assert!(p.x.abs() <= MAP_HALF + 5.0 && p.z.abs() <= MAP_HALF + 5.0, "left the map: {p:?}");
                assert!(p.y.abs() < 1.0e3, "flew away: {p:?}");
                assert!(p.mode >= 0 && p.mode <= mode::GULL, "mode out of range: {p:?}");
                assert!((0..=4).contains(&p.weapon), "weapon out of range");
            }
        });
    });
}

#[test]
fn nan_and_infinite_inputs_are_neutralised_by_sanitize() {
    let raw = InputLike { mx: f64::NAN, mz: f64::INFINITY, throttle: f64::NEG_INFINITY, steer: 1e300, aim: f64::NAN, pitch: f64::INFINITY, weapon: i32::MAX, ..Default::default() };
    let s = raw.sanitized();
    assert_eq!((s.mx, s.mz, s.throttle, s.steer, s.aim, s.weapon), (0.0, 0.0, 0.0, 100.0, 0.0, weapon::GRENADE));
    assert!(s.pitch.is_finite());
    TOWN.with(|town| {
        let mut p = PlayerMotion { x: 10.0, z: 10.0, grounded: true, veh: -1, ..Default::default() };
        let mut ctx = SimCtx::new(1.0 / 30.0, 0.0);
        for _ in 0..30 {
            step_player(town, &mut ctx, &mut p, &s, &EmptyWorld);
        }
        assert!(finite(&p));
    });
}
