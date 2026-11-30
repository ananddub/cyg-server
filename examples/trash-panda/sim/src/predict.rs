//! Glue to the cyg prediction ABI: the 27 sim fields as a `PredictState`, the wire input frame as a
//! `PredictInput` (+ `CygInput` with the `cyg` feature), and the cars a client saw as a `PredictWorld`.
//!
//! `predict_step_fn` is the body of the `#[predict_step]` export (kept un-annotated here so the
//! sim crate stays an rlib that both the room and a browser wasm can link without extra exports).

use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};

use crate::consts::{BIN_REACH, GULL_SNATCH_R, PICKUP_FOOD, TICK_RATE};
use crate::sim::{in_pickup_reach, in_snatch_reach, step_player, InputLike, Player, SeenCar, SeenManhole, SeenNpc, SeenPickup, SimCtx, WorldView};
use crate::town::Town;
use crate::train::CarPose;

/// The raccoon's 27 simulated fields, in `SIM_FIELDS` order, as the f32 values prediction carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, PredictState)]
pub struct Raccoon {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub vx: f32,
    pub vy: f32,
    pub vz: f32,
    pub yaw: f32,
    pub mode: f32,
    pub veh: f32,
    pub lx: f32,
    pub ly: f32,
    pub lz: f32,
    pub lyaw: f32,
    pub steer: f32,
    pub yaw_rate: f32,
    pub grounded: f32,
    pub weapon: f32,
    pub ammo1: f32,
    pub ammo2: f32,
    pub ammo3: f32,
    pub ammo4: f32,
    pub cd: f32,
    pub timer: f32,
    pub zoomies: f32,
    pub charge: f32,
    pub coyote: f32,
    pub stench: f32,
}

impl Raccoon {
    pub fn to_player(&self) -> Player {
        let f = |v: f32| f64::from(v);
        let i = |v: f32| if v.is_finite() { v.round() as i32 } else { 0 };
        Player {
            x: f(self.x),
            y: f(self.y),
            z: f(self.z),
            vx: f(self.vx),
            vy: f(self.vy),
            vz: f(self.vz),
            yaw: f(self.yaw),
            mode: i(self.mode),
            veh: i(self.veh),
            lx: f(self.lx),
            ly: f(self.ly),
            lz: f(self.lz),
            lyaw: f(self.lyaw),
            steer: f(self.steer),
            yaw_rate: f(self.yaw_rate),
            grounded: self.grounded != 0.0,
            weapon: i(self.weapon),
            ammo1: i(self.ammo1),
            ammo2: i(self.ammo2),
            ammo3: i(self.ammo3),
            ammo4: i(self.ammo4),
            cd: i(self.cd),
            timer: i(self.timer),
            zoomies: i(self.zoomies),
            charge: i(self.charge),
            coyote: i(self.coyote),
            stench: i(self.stench),
        }
    }

    pub fn from_player(p: &Player) -> Raccoon {
        let f = |v: f64| v as f32;
        let i = |v: i32| v as f32;
        Raccoon {
            x: f(p.x),
            y: f(p.y),
            z: f(p.z),
            vx: f(p.vx),
            vy: f(p.vy),
            vz: f(p.vz),
            yaw: f(p.yaw),
            mode: i(p.mode),
            veh: i(p.veh),
            lx: f(p.lx),
            ly: f(p.ly),
            lz: f(p.lz),
            lyaw: f(p.lyaw),
            steer: f(p.steer),
            yaw_rate: f(p.yaw_rate),
            grounded: if p.grounded { 1.0 } else { 0.0 },
            weapon: i(p.weapon),
            ammo1: i(p.ammo1),
            ammo2: i(p.ammo2),
            ammo3: i(p.ammo3),
            ammo4: i(p.ammo4),
            cd: i(p.cd),
            timer: i(p.timer),
            zoomies: i(p.zoomies),
            charge: i(p.charge),
            coyote: i(p.coyote),
            stench: i(p.stench),
        }
    }
}

/// Button bits of [`Cmd::Frame::buttons`].
pub mod button {
    pub const FIRE: u8 = 1;
    pub const JUMP: u8 = 2;
    pub const SPRINT: u8 = 4;
    pub const USE: u8 = 8;
    pub const NADE: u8 = 16;
    /// The shot leaves from the crosshair's line over the raccoon's back, not the gun (only read by the server).
    pub const EYE: u8 = 32;
}

/// One input frame on the wire: sticks as int8 ×100, `aim` in rad, `pitch` in 1/10000 rad.
#[derive(Debug, Clone, Copy, PartialEq, PredictInput)]
#[cfg_attr(feature = "cyg", derive(engine_sdk::CygInput))]
pub enum Cmd {
    Frame { mx: i8, mz: i8, throttle: i8, steer: i8, aim: f32, pitch: i16, buttons: u8, weapon: u8 },
}

impl Cmd {
    /// The sanitized sim input of this frame.
    pub fn to_input(&self) -> InputLike {
        let Cmd::Frame { mx, mz, throttle, steer, aim, pitch, buttons, weapon } = *self;
        InputLike {
            mx: f64::from(mx),
            mz: f64::from(mz),
            throttle: f64::from(throttle),
            steer: f64::from(steer),
            aim: f64::from(aim),
            fire: buttons & button::FIRE != 0,
            jump: buttons & button::JUMP != 0,
            sprint: buttons & button::SPRINT != 0,
            use_: buttons & button::USE != 0,
            nade: buttons & button::NADE != 0,
            weapon: i32::from(weapon),
            pitch: f64::from(pitch),
        }
        .sanitized()
    }
}

/// A car as the client froze it for a step.
#[derive(Debug, Clone, Copy, Default, PartialEq, PredictWorld)]
pub struct WorldCar {
    pub id: i32,
    pub kind: u8,
    /// bit 0: driven, bit 1: wreck.
    pub flags: u8,
    pub x: f32,
    pub z: f32,
    pub yaw: f32,
    pub vx: f32,
    pub vz: f32,
    pub half_w: f32,
    pub half_l: f32,
    pub roof: f32,
}

/// A loot can or loose pickup as the client sees it (only active ones are sent).
#[derive(Debug, Clone, Copy, Default, PartialEq, PredictWorld)]
pub struct WorldPickup {
    pub id: u32,
    pub kind: u8,
    /// bit 0: a gull (or anyone) carries it.
    pub flags: u8,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// What the predicted step reads that isn't the static town or a train: the room clock, the cars,
/// loot, and the few bits of dynamic state a bin / lamp post / manhole adds to the static town.
#[derive(Debug, Clone, Default, PartialEq, PredictWorld)]
#[predict_world(empty_ok)]
pub struct World {
    pub server_time: f64,
    /// 1 when our hp is full (snacks are only grabbed when hurt).
    pub hp_full: u8,
    /// 1 while the sewer is flooded (no manhole to enter).
    pub flooded: u8,
    #[predict_world(max = 16)]
    pub cars: Vec<WorldCar>,
    #[predict_world(max = 32)]
    pub pickups: Vec<WorldPickup>,
    /// Bins whose lid is off or that someone else sits in.
    #[predict_world(max = 16)]
    pub blocked_bins: Vec<u16>,
    /// Lamp posts already knocked over.
    #[predict_world(max = 64)]
    pub poles_down: Vec<u16>,
    /// Manholes whose lid is off.
    #[predict_world(max = 16)]
    pub open_manholes: Vec<u16>,
}

impl WorldCar {
    fn seen(&self) -> SeenCar {
        SeenCar {
            pose: CarPose {
                x: f64::from(self.x),
                z: f64::from(self.z),
                yaw: f64::from(self.yaw),
                vx: f64::from(self.vx),
                vz: f64::from(self.vz),
                half_l: f64::from(self.half_l),
                half_w: f64::from(self.half_w),
                roof: f64::from(self.roof),
            },
            id: self.id,
            kind: usize::from(self.kind),
            driven: self.flags & 1 != 0,
            wreck: self.flags & 2 != 0,
        }
    }
}

impl WorldView for World {
    fn cars(&self, x: f64, z: f64, r: f64, f: &mut dyn FnMut(&SeenCar)) {
        for c in &self.cars {
            let s = c.seen();
            if (s.pose.x - x).powi(2) + (s.pose.z - z).powi(2) <= r * r {
                f(&s);
            }
        }
    }
    fn car(&self, id: i32) -> Option<SeenCar> {
        self.cars.iter().find(|c| c.id == id).map(WorldCar::seen)
    }
    fn car_kind(&self, id: i32) -> usize {
        self.cars.iter().find(|c| c.id == id).map_or(0, |c| usize::from(c.kind))
    }
    fn pickup(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup> {
        self.pickups.iter().find_map(|pk| {
            let (px, py, pz) = (f64::from(pk.x), f64::from(pk.y), f64::from(pk.z));
            if (x - px).powi(2) + (z - pz).powi(2) > 1.5 * 1.5 {
                return None;
            }
            if i32::from(pk.kind) == PICKUP_FOOD && self.hp_full != 0 {
                return None;
            }
            in_pickup_reach(x, y, z, px, py, pz).then_some(SeenPickup { id: pk.id, kind: i32::from(pk.kind) })
        })
    }
    fn bin(&self, x: f64, y: f64, z: f64) -> i32 {
        let i = with_town(|t| t.nearest_bin(x, y, z, BIN_REACH));
        if i < 0 || self.blocked_bins.contains(&(i as u16)) { -1 } else { i }
    }
    fn poles(&self, x: f64, z: f64, r: f64, out: &mut smallvec::SmallVec<[u32; 8]>) {
        let mut near: Vec<u32> = Vec::new();
        with_town(|t| t.poles_near(x, z, r, &mut near));
        out.extend(near.into_iter().filter(|i| !self.poles_down.contains(&(*i as u16))));
    }
    fn npcs(&self, _: f64, _: f64, _: f64, _: f64, _: &mut smallvec::SmallVec<[SeenNpc; 8]>) {}
    fn manhole(&self, x: f64, z: f64, r: f64) -> Option<SeenManhole> {
        if self.flooded != 0 {
            return None;
        }
        let i = with_town(|t| t.nearest_manhole(x, z, r));
        (i >= 0).then(|| SeenManhole { i: i as usize, open: self.open_manholes.contains(&(i as u16)) })
    }
    fn snatch(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup> {
        let mut best = None;
        let mut best_d = f64::INFINITY;
        for pk in &self.pickups {
            let (px, py, pz) = (f64::from(pk.x), f64::from(pk.y), f64::from(pk.z));
            if pk.flags & 1 != 0 || (px - x).powi(2) + (pz - z).powi(2) > GULL_SNATCH_R * GULL_SNATCH_R {
                continue;
            }
            if !in_snatch_reach(x, y, z, px, py, pz, GULL_SNATCH_R) {
                continue;
            }
            let d = (px - x).powi(2) + (pz - z).powi(2);
            if d < best_d {
                best_d = d;
                best = Some(SeenPickup { id: pk.id, kind: i32::from(pk.kind) });
            }
        }
        best
    }
}

thread_local! {
    static TOWN: std::rc::Rc<Town> = std::rc::Rc::new(Town::load());
}

/// Runs `f` with the baked town (parsed once per thread / wasm instance).
pub fn with_town<R>(f: impl FnOnce(&Town) -> R) -> R {
    TOWN.with(|t| f(t))
}

/// A shared handle to the baked town (the same instance `with_town` reads), for state that
/// outlives one call (the server room keeps one).
pub fn town_rc() -> std::rc::Rc<Town> {
    TOWN.with(std::rc::Rc::clone)
}

/// The predicted step: `Raccoon` + one input frame + the frozen world → the next `Raccoon`.
/// The body of a `#[predict_step]` export (`fn step(&mut Raccoon, &Cmd, &World)`).
pub fn predict_step_fn(r: &mut Raccoon, cmd: &Cmd, world: &World) {
    let input = cmd.to_input();
    with_town(|town| {
        let mut ctx = SimCtx::new(1.0 / TICK_RATE, world.server_time);
        let mut p = r.to_player();
        step_player(town, &mut ctx, &mut p, &input, world);
        *r = Raccoon::from_player(&p);
    });
}
