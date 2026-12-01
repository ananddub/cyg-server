//! The shared, deterministic player step (port of `sim.ts`).
//!
//! The server runs it once per received input; the client reconciler runs it to predict, and again
//! to replay unacked inputs. It is a pure function of
//! `(player state, input frame, ctx.dt, ctx.time, the static town, the world view)`.
//!
//! Like the original it integrates in `f64` (a JS number) and rounds every float field of the
//! player to `f32` (the precision it travels at) at both ends of the step, so near-ties
//! (`grounded`, `y <= support`) resolve identically on both sides.

use smallvec::SmallVec;

use crate::sim::consts::*;
use crate::sim::hitscan::AIM_Q;
use crate::sim::town::{circle_obb, Contacts, Pen, Town, BIN_R, XZ};
use crate::sim::train::*;

// ---------------------------------------------------------------- shapes
/// A player's simulated state (the 27 `SIM_FIELDS`), and the predicted state: the browser's
/// `game.predict.wasm` names these fields (`cyg_fields`) and facings (`cyg_angles`) itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, cyg_shared_engine::PredictState)]
pub struct PlayerMotion {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    #[predict(angle)]
    pub yaw: f64,
    pub mode: i32,
    pub veh: i32,
    pub lx: f64,
    pub ly: f64,
    pub lz: f64,
    /// Facing relative to the platform while riding a roof.
    #[predict(angle)]
    pub lyaw: f64,
    pub steer: f64,
    pub yaw_rate: f64,
    pub grounded: bool,
    pub weapon: i32,
    pub ammo1: i32,
    pub ammo2: i32,
    pub ammo3: i32,
    pub ammo4: i32,
    pub cd: i32,
    pub timer: i32,
    /// Steps of the zoomies left (a coffee).
    pub zoomies: i32,
    /// Steps a stink bomb has been wound up.
    pub charge: i32,
    /// Steps left in which a jump still works after walking off an edge.
    pub coyote: i32,
    /// Sewer air breathed.
    pub stench: i32,
}

/// One input frame (the wire's int8 ×100 sticks, already widened).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InputLike {
    pub mx: f64,
    pub mz: f64,
    pub throttle: f64,
    pub steer: f64,
    pub aim: f64,
    pub fire: bool,
    pub jump: bool,
    pub sprint: bool,
    pub use_: bool,
    pub weapon: i32,
    /// G (or LT) held: winding up a stink bomb, whatever you hold.
    pub nade: bool,
    /// How far up a shot flies (1/AIM_Q rad).
    pub pitch: f64,
}

impl InputLike {
    /// Make an input safe to feed the step (what the server does with a client frame): NaN/inf and
    /// out-of-range values are clamped, `weapon` is a valid index.
    pub fn sanitized(mut self) -> InputLike {
        fn stick(v: f64) -> f64 {
            if v.is_finite() { v.round().clamp(-100.0, 100.0) } else { 0.0 }
        }
        self.mx = stick(self.mx);
        self.mz = stick(self.mz);
        self.throttle = stick(self.throttle);
        self.steer = stick(self.steer);
        self.aim = if self.aim.is_finite() { self.aim } else { 0.0 };
        self.pitch = if self.pitch.is_finite() { self.pitch.clamp(-AIM_Q * 1.6, AIM_Q * 1.6) } else { 0.0 };
        self.weapon = self.weapon.clamp(0, weapon::GRENADE);
        self
    }
}

/// A grenade-like ballistic body (a stink bomb, a dropping, loot).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GrenadeLike {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
}

/// A lamp post knocked over: which one, and which way it falls (`pole_fall`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoleKnock {
    pub i: u32,
    pub fall: i32,
}

/// A townsperson a driven car ran over. `at`: when in the step the car reached them (0 < at <= 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunOver {
    pub key: u32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub at: f64,
}

/// A townsperson a car can hit, where the acting player saw them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeenNpc {
    pub key: u32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// A car as the acting player saw it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SeenCar {
    pub pose: CarPose,
    pub id: i32,
    pub kind: usize,
    pub driven: bool,
    pub wreck: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeenPickup {
    pub id: u32,
    pub kind: i32,
}

/// A manhole near the acting player: which one, and whether its lid is off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeenManhole {
    pub i: usize,
    pub open: bool,
}

/// The golden dumpster is solid and you can stand on it: it is listed as a wreck with this id.
pub const CRATE_ID: i32 = -2;

/// What the step reads about the moving world (cars, loot, bins, lamp posts, townsfolk, manholes).
pub trait WorldView {
    /// Calls `f` for each car within `r` of (x, z), as the acting player saw them.
    fn cars(&self, x: f64, z: f64, r: f64, f: &mut impl FnMut(&SeenCar));
    /// A specific car, or `None` when it no longer exists.
    fn car(&self, id: i32) -> Option<SeenCar>;
    /// The type index of car `id`.
    fn car_kind(&self, id: i32) -> usize;
    /// A full loot can within grabbing reach of (x, y, z), if any.
    fn pickup(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup>;
    /// The trash can a raccoon at (x, y, z) can dive into, or -1.
    fn bin(&self, x: f64, y: f64, z: f64) -> i32;
    /// The lamp posts still standing within `r` of (x, z) (indices into `city.poles`).
    fn poles(&self, x: f64, z: f64, r: f64, out: &mut SmallVec<[u32; 8]>);
    /// The townsfolk a car can hit within `r` of (x, z), where the acting player saw them at `time`.
    fn npcs(&self, x: f64, z: f64, r: f64, time: f64, out: &mut SmallVec<[SeenNpc; 8]>);
    /// The manhole whose cover is nearest (x, z) within `r`, and whether its lid is off.
    fn manhole(&self, x: f64, z: f64, r: f64) -> Option<SeenManhole>;
    /// Loot a gull at (x, y, z) can snatch.
    fn snatch(&self, x: f64, y: f64, z: f64) -> Option<SeenPickup>;
}

/// A world with nothing in it (no cars, loot, bins, posts, townsfolk, lids).
#[derive(Debug, Clone, Copy, Default)]
pub struct EmptyWorld;

impl WorldView for EmptyWorld {
    fn cars(&self, _: f64, _: f64, _: f64, _: &mut impl FnMut(&SeenCar)) {}
    fn car(&self, _: i32) -> Option<SeenCar> {
        None
    }
    fn car_kind(&self, _: i32) -> usize {
        0
    }
    fn pickup(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        None
    }
    fn bin(&self, _: f64, _: f64, _: f64) -> i32 {
        -1
    }
    fn poles(&self, _: f64, _: f64, _: f64, _: &mut SmallVec<[u32; 8]>) {}
    fn npcs(&self, _: f64, _: f64, _: f64, _: f64, _: &mut SmallVec<[SeenNpc; 8]>) {}
    fn manhole(&self, _: f64, _: f64, _: f64) -> Option<SeenManhole> {
        None
    }
    fn snatch(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        None
    }
}

/// The step's context: inputs (`dt`, `time`, `frozen`) and the outputs `step_player` writes.
#[derive(Debug, Clone, Default)]
pub struct SimCtx {
    /// Fixed step in seconds.
    pub dt: f64,
    /// Reckon stamp of this input (room ms): trains are evaluated here.
    pub time: f64,
    /// The round hasn't started for this input: look around, but not move, shoot or grab.
    pub frozen: bool,
    /// Out: the loot can this step emptied (its id), or -1.
    pub picked: i32,
    /// Out: the stink bomb this step let go of.
    pub thrown: Option<GrenadeLike>,
    /// Out: the lamp posts this step's car knocked over.
    pub knocked: SmallVec<[PoleKnock; 4]>,
    /// Out: the townsfolk this step's car ran over.
    pub run_over: SmallVec<[RunOver; 4]>,
    /// Out: the manhole this step dove down or climbed out of, or -1.
    pub hole: i32,
    /// Out: the manholes this step's sewer run passed under or stopped at, in order.
    pub rattled: SmallVec<[u32; 8]>,
    /// Out: a gull's dropping let go of this step.
    pub poop: Option<GrenadeLike>,
    /// Out: the loot a gull snatched this step (its id), or -1.
    pub snatched: i32,
    /// Out: the loot a gull let go of this step (what kind).
    pub dropped: Option<(GrenadeLike, i32)>,
}

impl SimCtx {
    pub fn new(dt: f64, time: f64) -> SimCtx {
        SimCtx { dt, time, picked: -1, hole: -1, snatched: -1, ..Default::default() }
    }
}

// ---------------------------------------------------------------- events
pub const EV_JUMP: u32 = 1;
pub const EV_LAND: u32 = 2;
pub const EV_FIRE: u32 = 4;
pub const EV_THROW: u32 = 8;
pub const EV_ENTER: u32 = 16;
pub const EV_EXIT: u32 = 32;
pub const EV_TRAIN_HIT: u32 = 64;
pub const EV_CLIMB: u32 = 128;
pub const EV_CRASH: u32 = 256;
pub const EV_ROOF_LAND: u32 = 512;
pub const EV_FALL_OFF: u32 = 1024;
pub const EV_PUNCH: u32 = 2048;
pub const EV_PICKUP: u32 = 4096;
pub const EV_COUPLE: u32 = 8192;
pub const EV_HIDE: u32 = 16384;
pub const EV_UNHIDE: u32 = 32768;
pub const EV_DAZE: u32 = 65536;
pub const EV_WALL: u32 = 131072;
pub const EV_SEWER: u32 = 1 << 18;
pub const EV_UNSEWER: u32 = 1 << 19;
pub const EV_ARRIVE: u32 = 1 << 20;
pub const EV_POOP: u32 = 1 << 21;
pub const EV_SNATCH: u32 = 1 << 22;
pub const EV_DROP: u32 = 1 << 23;

// ---------------------------------------------------------------- helpers
pub fn wrap_angle(a: f64) -> f64 {
    let mut a = (a + std::f64::consts::PI) % (std::f64::consts::PI * 2.0);
    if a < 0.0 {
        a += std::f64::consts::PI * 2.0;
    }
    a - std::f64::consts::PI
}

/// `clamp(v, lo, hi)` as the original wrote it (never panics, NaN passes through).
#[inline]
pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

/// Is a loot can at (x, y, z) within grabbing reach of `p`?
pub fn in_pickup_reach(px: f64, py: f64, pz: f64, x: f64, y: f64, z: f64) -> bool {
    (px - x).powi(2) + (pz - z).powi(2) <= 1.5 * 1.5 && (py - y).abs() <= 1.6
}

impl PlayerMotion {
    /// Round every float field to float32, the precision it travels at.
    pub fn commit_f32(&mut self) {
        let f = |v: f64| f64::from(v as f32);
        self.x = f(self.x);
        self.y = f(self.y);
        self.z = f(self.z);
        self.vx = f(self.vx);
        self.vy = f(self.vy);
        self.vz = f(self.vz);
        self.yaw = f(self.yaw);
        self.lyaw = f(self.lyaw);
        self.lx = f(self.lx);
        self.ly = f(self.ly);
        self.lz = f(self.lz);
        self.steer = f(self.steer);
        self.yaw_rate = f(self.yaw_rate);
    }
}

pub fn get_ammo(p: &PlayerMotion, w: i32) -> f64 {
    match w {
        weapon::PISTOL => f64::from(p.ammo1),
        weapon::SMG => f64::from(p.ammo2),
        weapon::SHOTGUN => f64::from(p.ammo3),
        weapon::GRENADE => f64::from(p.ammo4),
        _ => f64::INFINITY,
    }
}

pub fn add_ammo(p: &mut PlayerMotion, w: i32, n: i32) {
    match w {
        weapon::PISTOL => p.ammo1 = (p.ammo1.saturating_add(n)).clamp(0, 999),
        weapon::SMG => p.ammo2 = (p.ammo2.saturating_add(n)).clamp(0, 999),
        weapon::SHOTGUN => p.ammo3 = (p.ammo3.saturating_add(n)).clamp(0, 999),
        weapon::GRENADE => p.ammo4 = (p.ammo4.saturating_add(n)).clamp(0, 99),
        _ => {}
    }
}

/// Local (platform frame) → world. Local +Z = platform forward, +X = its left.
pub fn local_to_world(pl: &CarPose, lx: f64, lz: f64) -> XZ {
    let c = pl.yaw.cos();
    let s = pl.yaw.sin();
    XZ { x: pl.x + lx * c + lz * s, z: pl.z - lx * s + lz * c }
}

/// World → local (platform frame).
pub fn world_to_local(pl: &CarPose, x: f64, z: f64) -> XZ {
    let c = pl.yaw.cos();
    let s = pl.yaw.sin();
    let dx = x - pl.x;
    let dz = z - pl.z;
    XZ { x: dx * c - dz * s, z: dx * s + dz * c }
}

/// Off the rails by more than this (m), no train car is close enough to matter.
const NEAR_TRACK: f64 = 12.0;

/// The car whose roof a `Mode::Roof` rider stands on.
pub fn platform_of(p: &PlayerMotion, world: &impl WorldView) -> Option<CarPose> {
    world.car(p.veh).map(|c| c.pose)
}

fn idx(v: i32) -> Option<usize> {
    usize::try_from(v).ok()
}

// ---------------------------------------------------------------- main step
fn freeze_input(cmd: &InputLike) -> InputLike {
    InputLike { aim: cmd.aim, weapon: cmd.weapon, ..Default::default() }
}

/// Advance one player by one input. Returns a bitmask of `EV_*` events.
pub fn step_player(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, cmd_in: &InputLike, world: &impl WorldView) -> u32 {
    let mut ev = 0u32;
    ctx.picked = -1;
    ctx.thrown = None;
    ctx.knocked.clear();
    ctx.run_over.clear();
    ctx.hole = -1;
    ctx.rattled.clear();
    ctx.poop = None;
    ctx.snatched = -1;
    ctx.dropped = None;
    let frozen_cmd;
    let cmd = if ctx.frozen {
        frozen_cmd = freeze_input(cmd_in);
        &frozen_cmd
    } else {
        cmd_in
    };
    p.commit_f32();
    // (a state off the wire may be anything: keep the weapon index valid)
    if !(weapon::FISTS..=weapon::GRENADE).contains(&p.weapon) {
        p.weapon = weapon::FISTS;
    }
    if p.zoomies > 0 {
        p.zoomies = if p.mode == mode::DEAD || p.mode == mode::GULL { 0 } else { p.zoomies - 1 };
    }
    if p.mode == mode::SEWER {
        p.stench = p.stench.saturating_add(SEWER_AIR_REFILL).min(SEWER_AIR);
    } else if p.stench > 0 {
        p.stench = if p.mode == mode::DEAD || p.mode == mode::GULL { 0 } else { p.stench - 1 };
    }
    match p.mode {
        mode::FOOT => ev |= step_foot(town, ctx, p, cmd, world, true),
        mode::KNOCKED | mode::DEAD => ev |= step_foot(town, ctx, p, cmd, world, false),
        mode::DRIVING => ev |= step_driving(town, ctx, p, cmd, world),
        mode::ROOF => ev |= step_riding(ctx, p, cmd, world),
        mode::TRAIN => ev |= step_train(ctx, p, cmd),
        mode::HIDDEN => ev |= step_hidden(town, ctx, p, cmd),
        mode::WALL => ev |= step_wall(town, ctx, p, cmd),
        mode::SEWER => ev |= step_sewer(town, ctx, p, cmd),
        mode::GULL => {
            ev |= step_gull(town, ctx, p, cmd, world);
            p.commit_f32();
            return ev;
        }
        _ => {}
    }
    if p.mode != mode::DEAD && p.mode != mode::KNOCKED && p.mode != mode::WALL && p.mode != mode::SEWER {
        ev |= step_weapon(ctx, p, cmd);
    } else {
        if p.cd > 0 {
            p.cd -= 1;
        }
        p.charge = 0;
    }
    if p.mode != mode::DEAD && p.mode != mode::DRIVING && p.mode != mode::HIDDEN && p.mode != mode::SEWER && !ctx.frozen {
        if let Some(pk) = world.pickup(p.x, p.y, p.z) {
            if (weapon::FISTS..=weapon::GRENADE).contains(&pk.kind) {
                add_ammo(p, pk.kind, WEAPONS[pk.kind as usize].pickup_ammo);
                if p.charge == 0 && (pk.kind != weapon::GRENADE || p.weapon == weapon::FISTS) {
                    p.weapon = pk.kind;
                }
            } else if pk.kind == PICKUP_ZOOMIES {
                p.zoomies = ticks(ZOOMIES_MS / 1000.0);
            }
            ctx.picked = pk.id as i32;
            ev |= EV_PICKUP;
        }
    }
    p.commit_f32();
    ev
}

// ---------------------------------------------------------------- weapons
fn winding_up(p: &PlayerMotion, cmd: &InputLike) -> bool {
    cmd.nade || (cmd.fire && p.weapon == weapon::GRENADE)
}

fn step_weapon(ctx: &mut SimCtx, p: &mut PlayerMotion, cmd: &InputLike) -> u32 {
    if p.cd > 0 {
        p.cd -= 1;
    }
    if p.charge > 0 {
        if ctx.frozen || p.mode == mode::HIDDEN || p.ammo4 <= 0 {
            p.charge = 0;
            return 0;
        }
        if winding_up(p, cmd) {
            if p.charge < GRENADE_CHARGE_STEPS {
                p.charge += 1;
            }
            return 0;
        }
        let power = f64::from(p.charge) / f64::from(GRENADE_CHARGE_STEPS);
        p.charge = 0;
        add_ammo(p, weapon::GRENADE, -1);
        p.cd = WEAPONS[weapon::GRENADE as usize].cooldown;
        ctx.thrown = Some(grenade_launch(p, cmd.aim, power));
        return EV_THROW;
    }
    let want = cmd.weapon;
    if want != p.weapon && (weapon::FISTS..=weapon::GRENADE).contains(&want) && get_ammo(p, want) > 0.0 {
        p.weapon = want;
    }
    if get_ammo(p, p.weapon) <= 0.0 {
        p.weapon = if p.ammo2 > 0 {
            weapon::SMG
        } else if p.ammo3 > 0 {
            weapon::SHOTGUN
        } else if p.ammo1 > 0 {
            weapon::PISTOL
        } else {
            weapon::FISTS
        };
    }
    if p.cd > 0 {
        return 0;
    }
    if winding_up(p, cmd) && p.ammo4 > 0 && p.mode != mode::HIDDEN {
        p.charge = 1;
        return 0;
    }
    if !cmd.fire || p.weapon == weapon::GRENADE {
        return 0;
    }
    if p.mode == mode::DRIVING && p.weapon == weapon::FISTS {
        return 0;
    }
    p.cd = WEAPONS[p.weapon as usize].cooldown;
    if p.weapon == weapon::FISTS {
        return EV_PUNCH;
    }
    add_ammo(p, p.weapon, -1);
    if p.weapon == weapon::SHOTGUN && p.mode == mode::FOOT {
        blast_kick(p, cmd);
    }
    EV_FIRE
}

/// The Blunderbuss's kick (m/s): back along the shot, and (fired down, in the air) up.
pub const BLAST_KICK: f64 = 11.0;
pub const BLAST_LIFT: f64 = 7.0;

fn blast_kick(p: &mut PlayerMotion, cmd: &InputLike) {
    let pitch = cmd.pitch / AIM_Q;
    let back = BLAST_KICK * pitch.cos();
    p.vx -= cmd.aim.sin() * back;
    p.vz -= cmd.aim.cos() * back;
    if !p.grounded && pitch < 0.0 {
        p.vy = (p.vy.max(0.0) + BLAST_LIFT * -pitch.sin()).min(BLAST_LIFT);
    }
}

// ---------------------------------------------------------------- on foot
fn turn_toward(p: &mut PlayerMotion, target: f64, max_step: f64) {
    let d = wrap_angle(target - p.yaw);
    p.yaw += clamp(d, -max_step, max_step);
}

fn turn_local_toward(p: &mut PlayerMotion, target: f64, max_step: f64) {
    let d = wrap_angle(target - p.lyaw);
    p.lyaw += clamp(d, -max_step, max_step);
}

#[inline]
fn fall_daze_vy() -> f64 {
    (2.0 * GRAVITY * FALL_DAZE_H).sqrt()
}

/// In the air, pushing into a side whose roof is within reach: grab it and climb up.
fn grabs(control: bool, grounded: bool, y: f64, roof: f64, cmd: &InputLike, n: &Pen) -> bool {
    control && !grounded && roof - y <= CLIMB_REACH && (cmd.mx * n.x + cmd.mz * n.z) / 100.0 < -CLIMB_PUSH
}

fn step_foot(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, cmd: &InputLike, world: &impl WorldView, control: bool) -> u32 {
    let mut ev = 0u32;
    let dt = ctx.dt;
    if control {
        let mut mx = cmd.mx / 100.0;
        let mut mz = cmd.mz / 100.0;
        let settling = p.timer > 0;
        if settling {
            p.timer -= 1;
            mx = 0.0;
            mz = 0.0;
        }
        let ml = mx.hypot(mz);
        if ml > 1.0 {
            mx /= ml;
            mz /= ml;
        }
        let speed = if p.zoomies > 0 { ZOOMIES_SPEED } else if cmd.sprint { RUN_SPEED } else { WALK_SPEED };
        let k = (if p.grounded { 16.0 } else { 5.0 } * dt).min(1.0);
        p.vx += (mx * speed - p.vx) * k;
        p.vz += (mz * speed - p.vz) * k;
        if cmd.fire || cmd.nade || p.charge > 0 || (p.weapon != weapon::FISTS && p.zoomies <= 0) {
            turn_toward(p, cmd.aim, 20.0 * dt);
        } else if ml > 0.1 {
            turn_toward(p, mx.atan2(mz), 14.0 * dt);
        }
        if cmd.jump && !settling && (p.grounded || (p.coyote > 0 && p.vy <= 0.0)) {
            p.vy = JUMP_VELOCITY;
            p.grounded = false;
            p.coyote = 0;
            ev |= EV_JUMP;
        }
    } else {
        if p.grounded {
            let f = (1.0 - 6.0 * dt).max(0.0);
            p.vx *= f;
            p.vz *= f;
        }
        p.yaw += (p.vx.abs() + p.vz.abs()) * 0.15 * dt;
        if p.mode == mode::KNOCKED {
            if p.timer > 0 {
                p.timer -= 1;
            }
            if p.timer == 0 && p.grounded {
                p.mode = mode::FOOT;
            }
        }
    }

    p.vy -= GRAVITY * dt;
    let prev_y = p.y;
    p.x += p.vx * dt;
    p.z += p.vz * dt;
    p.y += p.vy * dt;
    let yq = prev_y.max(p.y);

    let use_ledges = control && (!p.grounded || p.zoomies > 0);
    let mut contacts = Contacts::default();
    let run_vx = p.vx;
    let run_vz = p.vz;
    let mut xz = XZ::default();
    let mut pos = XZ { x: p.x, z: p.z };
    let hit = town.collide_body(&mut pos, p.y, yq, PLAYER_RADIUS, PLAYER_HEIGHT, Some(&mut xz), if use_ledges { Some(&mut contacts) } else { None });
    p.x = pos.x;
    p.z = pos.z;
    if hit {
        let nl = xz.x.hypot(xz.z);
        if nl > 0.0 {
            let nx = xz.x / nl;
            let nz = xz.z / nl;
            let vn = p.vx * nx + p.vz * nz;
            if vn < 0.0 {
                let bounce = if control { 1.0 } else { 1.5 };
                p.vx -= vn * nx * bounce;
                p.vz -= vn * nz * bounce;
            }
        }
    }

    if p.vy > 0.0 {
        let ceil = town.ceiling_above(p.x, p.z, prev_y + PLAYER_HEIGHT - 0.05);
        if p.y + PLAYER_HEIGHT > ceil {
            p.y = ceil - PLAYER_HEIGHT;
            p.vy = 0.0;
        }
    }

    let mut support = town.ground_height(p.x, p.z, yq);
    let mut landed_on: Option<SeenCar> = None;
    let mut grab_car: Option<SeenCar> = None;
    let mut n = Pen::default();
    let mut cars: SmallVec<[SeenCar; 8]> = SmallVec::new();
    world.cars(p.x, p.z, 5.0, &mut |c| cars.push(*c));
    for c in &cars {
        let cp = &c.pose;
        if !circle_obb(p.x, p.z, PLAYER_RADIUS, cp.x, cp.z, cp.yaw, cp.half_w, cp.half_l, Some(&mut n)) {
            continue;
        }
        if yq >= cp.roof - 0.25 {
            if cp.roof > support && over_roof(cp, p.x, p.z, ROOF_LAND_EDGE) {
                support = cp.roof;
                landed_on = if c.wreck { None } else { Some(*c) };
            }
        } else {
            if grab_car.is_none() && !c.wreck && grabs(control, p.grounded, p.y, cp.roof, cmd, &n) {
                grab_car = Some(*c);
            }
            p.x += n.x * n.depth;
            p.z += n.z * n.depth;
            let vn = p.vx * n.x + p.vz * n.z;
            if vn < 0.0 {
                p.vx -= vn * n.x;
                p.vz -= vn * n.z;
            }
        }
    }

    let mut train_slot: i32 = -1;
    let mut grab_slot: i32 = -1;
    let near_track = track_distance(p.x, p.z).abs() < NEAR_TRACK;
    let mut t = CarPose::default();
    if near_track {
        for slot in 0..TRAIN_SLOTS {
            train_car_pose(slot, ctx.time, &mut t);
            let dx = p.x - t.x;
            let dz = p.z - t.z;
            if dx * dx + dz * dz > 60.0 {
                continue;
            }
            if !circle_obb(p.x, p.z, PLAYER_RADIUS, t.x, t.z, t.yaw, t.half_w, t.half_l, Some(&mut n)) {
                continue;
            }
            if yq >= t.roof - 0.3 {
                if control && t.roof > support && on_train_roof(slot, &t, p.x, p.z) {
                    support = t.roof;
                    train_slot = slot as i32;
                    landed_on = None;
                }
            } else if p.mode != mode::DEAD {
                let closing = t.vx * n.x + t.vz * n.z - (p.vx * n.x + p.vz * n.z).max(0.0);
                if closing > TRAIN_HIT_SPEED {
                    p.mode = mode::KNOCKED;
                    p.timer = ticks(1.6);
                    p.vx = t.vx * 1.2 + n.x * 7.0;
                    p.vz = t.vz * 1.2 + n.z * 7.0;
                    p.vy = 10.0;
                    p.grounded = false;
                    p.y = p.y.max(0.2);
                    return ev | EV_TRAIN_HIT;
                }
                if grab_slot < 0 && grabs(control, p.grounded, p.y, t.roof, cmd, &n) {
                    grab_slot = slot as i32;
                }
                p.x += n.x * n.depth;
                p.z += n.z * n.depth;
                let vn = (p.vx - t.vx) * n.x + (p.vz - t.vz) * n.z;
                if vn < 0.0 {
                    p.vx -= vn * n.x;
                    p.vz -= vn * n.z;
                }
            }
        }
    }

    if let Some(gc) = grab_car {
        let l = world_to_local(&gc.pose, p.x, p.z);
        let hw = gc.pose.half_w;
        let hl = gc.pose.half_l;
        enter_ride(p, mode::ROOF, gc.id, clamp(l.x, -hw * 0.6, hw * 0.6), gc.pose.roof, clamp(l.z, -hl * 0.5, hl * 0.5), gc.pose.yaw);
        p.timer = ticks(CLIMB_SETTLE);
        return ev | EV_CLIMB;
    }
    if grab_slot >= 0 {
        let gs = grab_slot as usize;
        train_car_pose(gs, ctx.time, &mut t);
        let l = world_to_local(&t, p.x, p.z);
        enter_ride(p, mode::TRAIN, grab_slot, clamp(l.x, -0.8, 0.8), t.roof, train_u(gs, clamp(l.z, -t.half_l + 0.6, t.half_l - 0.6)), t.yaw);
        p.timer = ticks(CLIMB_SETTLE);
        return ev | EV_CLIMB;
    }
    if use_ledges && !p.grounded && contacts.n > 0 && p.y > support && ledge_grab(town, p, cmd, &contacts, LEDGE_REACH, CLIMB_PUSH) {
        return ev | EV_CLIMB;
    }
    if use_ledges && contacts.n > 0 && p.zoomies > 0 && p.timer == 0 && p.charge == 0 && wall_grab(p, cmd, &contacts, run_vx, run_vz) {
        if p.y < support {
            p.y = support;
        }
        return ev | EV_WALL;
    }

    if p.y <= support {
        if !p.grounded && prev_y > support + 0.25 {
            ev |= EV_LAND;
        }
        let impact = -p.vy;
        p.y = support;
        if control && landed_on.is_none() && train_slot < 0 && impact >= fall_daze_vy() {
            p.mode = mode::KNOCKED;
            p.timer = ticks(FALL_DAZE);
            p.vy = 0.0;
            p.vx *= 0.3;
            p.vz *= 0.3;
            p.grounded = true;
            p.coyote = 0;
            return ev | EV_DAZE;
        }
        if p.vy < 0.0 {
            p.vy = if control { 0.0 } else { -p.vy * 0.35 };
        }
        if p.vy.abs() < 1.5 {
            p.vy = 0.0;
            p.grounded = true;
        } else {
            p.grounded = false;
        }
        if let Some(lc) = landed_on {
            if control {
                let l = world_to_local(&lc.pose, p.x, p.z);
                enter_ride(p, mode::ROOF, lc.id, l.x, lc.pose.roof, l.z, lc.pose.yaw);
                return ev | EV_ROOF_LAND;
            }
        }
        if train_slot >= 0 {
            let ts = train_slot as usize;
            train_car_pose(ts, ctx.time, &mut t);
            let l = world_to_local(&t, p.x, p.z);
            enter_ride(p, mode::TRAIN, train_slot, l.x, t.roof, train_u(ts, l.z), t.yaw);
            return ev | EV_ROOF_LAND;
        }
    } else if p.grounded && p.y - support < 0.3 && p.vy <= 0.0 {
        p.y = support;
        p.vy = 0.0;
    } else {
        p.grounded = false;
    }
    p.coyote = if p.grounded { COYOTE_STEPS } else { p.coyote.saturating_sub(1).max(0) };

    if !control {
        return ev;
    }

    if p.grounded && p.y < 0.3 && !ctx.frozen && can_dive(p) {
        if let Some(h) = world.manhole(p.x, p.z, MANHOLE_FALL_R) {
            if h.open {
                return ev | into_sewer(town, ctx, p, h.i);
            }
        }
    }

    if cmd.use_ {
        let target = if p.y < CAR_ENTER_Y { nearest_car(world, p.x, p.z, 1.4) } else { None };
        let bi = world.bin(p.x, p.y, p.z);
        let bin = idx(bi).and_then(|i| town.city.bins.get(i));
        let mh = if p.y < 0.6 && can_dive(p) { world.manhole(p.x, p.z, MANHOLE_REACH) } else { None };
        let car_gap = target.as_ref().map_or(f64::INFINITY, |t| obb_gap(&t.pose, p.x, p.z));
        let bin_gap = bin.map_or(f64::INFINITY, |b| (p.x - b.x).hypot(p.z - b.z) - BIN_R);
        let hole_gap = mh.and_then(|h| town.sewer.manholes.get(h.i)).map_or(f64::INFINITY, |m| (p.x - m.x).hypot(p.z - m.z));
        if let Some(h) = mh {
            if p.charge == 0 && hole_gap < bin_gap && hole_gap < car_gap {
                return ev | into_sewer(town, ctx, p, h.i);
            }
        }
        if let Some(b) = bin {
            if p.charge == 0 && !(target.is_some() && car_gap < bin_gap) {
                p.mode = mode::HIDDEN;
                p.veh = bi;
                p.x = b.x;
                p.z = b.z;
                p.y = b.y;
                p.vx = 0.0;
                p.vy = 0.0;
                p.vz = 0.0;
                p.grounded = true;
                p.coyote = 0;
                return ev | EV_HIDE;
            }
        }
        if let Some(tg) = target {
            p.mode = mode::DRIVING;
            p.veh = tg.id;
            p.x = tg.pose.x;
            p.z = tg.pose.z;
            p.y = 0.0;
            p.vx = tg.pose.vx;
            p.vz = tg.pose.vz;
            p.vy = 0.0;
            p.yaw += wrap_angle(tg.pose.yaw - p.yaw);
            p.steer = 0.0;
            p.yaw_rate = 0.0;
            p.timer = 0;
            p.grounded = true;
            p.coyote = 0;
            return ev | EV_ENTER;
        }
    }
    ev
}

/// In the air, pushing into a wall whose top is within reach: grab it and climb up onto a real floor just inside its edge.
fn ledge_grab(town: &Town, p: &mut PlayerMotion, cmd: &InputLike, c: &Contacts, reach: f64, push: f64) -> bool {
    for k in 0..c.n {
        if !c.grab[k] {
            continue;
        }
        let top = c.top[k];
        let rise = top - p.y;
        if rise <= STEP_UP || rise > reach {
            continue;
        }
        let nx = c.nx[k];
        let nz = c.nz[k];
        if (cmd.mx * nx + cmd.mz * nz) / 100.0 >= -push {
            continue;
        }
        let qx = p.x - nx * (PLAYER_RADIUS + LEDGE_IN);
        let qz = p.z - nz * (PLAYER_RADIUS + LEDGE_IN);
        let floor = town.ground_height(qx, qz, top + 0.2);
        if (floor - top).abs() > 0.25 {
            continue;
        }
        let mut q = XZ { x: qx, z: qz };
        if town.collide_body(&mut q, floor, floor, PLAYER_RADIUS, PLAYER_HEIGHT, None, None) {
            continue;
        }
        if town.ceiling_above(qx, qz, floor) < floor + PLAYER_HEIGHT {
            continue;
        }
        p.mode = mode::FOOT;
        p.veh = -1;
        p.x = qx;
        p.z = qz;
        p.y = floor;
        p.vx = 0.0;
        p.vy = 0.0;
        p.vz = 0.0;
        p.grounded = true;
        p.coyote = 0;
        p.timer = ticks(CLIMB_SETTLE);
        return true;
    }
    false
}

/// Steps after sticking to a wall that Space doesn't kick off it yet.
fn wall_grip_steps() -> i32 {
    ticks(0.15)
}

/// With the zoomies, running squarely into a wall: stick to it.
fn wall_grab(p: &mut PlayerMotion, cmd: &InputLike, c: &Contacts, run_vx: f64, run_vz: f64) -> bool {
    let mx = cmd.mx / 100.0;
    let mz = cmd.mz / 100.0;
    let mut best: i32 = -1;
    let mut push = -WALL_PUSH;
    for k in 0..c.n {
        if !c.grab[k] {
            continue;
        }
        let d = mx * c.nx[k] + mz * c.nz[k];
        if d < push {
            push = d;
            best = k as i32;
        }
    }
    if best < 0 {
        return false;
    }
    let b = best as usize;
    let nx = c.nx[b];
    let nz = c.nz[b];
    let tx = nz;
    let tz = -nx;
    let vt = clamp(run_vx * tx + run_vz * tz, -WALL_SPEED, WALL_SPEED);
    p.mode = mode::WALL;
    p.veh = -1;
    p.lx = nx.atan2(nz);
    p.lyaw = p.lx;
    p.yaw += wrap_angle((-nx).atan2(-nz) - p.yaw);
    p.vx = tx * vt;
    p.vz = tz * vt;
    p.vy = clamp(p.vy.max(-(run_vx * nx + run_vz * nz)), 0.0, WALL_SPEED);
    p.grounded = false;
    p.coyote = 0;
    p.timer = wall_grip_steps();
    true
}

/// Crawling up a wall into the floating slab over us: onto it, if it's thin and there's room to stand.
fn slab_hop(town: &Town, p: &mut PlayerMotion) -> bool {
    let under = town.ceiling_above(p.x, p.z, p.y + PLAYER_HEIGHT / 2.0);
    let floor = town.ground_height(p.x, p.z, under + 1.0);
    if under == f64::INFINITY || floor <= under {
        return false;
    }
    let mut q = XZ { x: p.x, z: p.z };
    if town.collide_body(&mut q, floor, floor, PLAYER_RADIUS - 0.02, PLAYER_HEIGHT, None, None) {
        return false;
    }
    if town.ceiling_above(p.x, p.z, floor) < floor + PLAYER_HEIGHT {
        return false;
    }
    p.mode = mode::FOOT;
    p.veh = -1;
    p.y = floor;
    p.vx = 0.0;
    p.vy = 0.0;
    p.vz = 0.0;
    p.grounded = true;
    p.coyote = 0;
    p.timer = ticks(CLIMB_SETTLE);
    true
}

/// Let go of a wall: on foot, in the air, moving at (vx, vy, vz).
fn off_wall(p: &mut PlayerMotion, vx: f64, vy: f64, vz: f64) {
    p.mode = mode::FOOT;
    p.veh = -1;
    p.vx = vx;
    p.vy = vy;
    p.vz = vz;
    p.grounded = false;
    p.coyote = 0;
    p.timer = 0;
}

// ---------------------------------------------------------------- crawling on a wall
fn step_wall(town: &Town, ctx: &SimCtx, p: &mut PlayerMotion, cmd: &InputLike) -> u32 {
    let dt = ctx.dt;
    let mut nx = p.lyaw.sin();
    let mut nz = p.lyaw.cos();
    if p.zoomies == 0 {
        off_wall(p, nx, p.vy.min(0.0), nz);
        return EV_FALL_OFF;
    }
    let mut mx = cmd.mx / 100.0;
    let mut mz = cmd.mz / 100.0;
    let ml = mx.hypot(mz);
    if ml > 1.0 {
        mx /= ml;
        mz /= ml;
    }
    if ml < 0.2 {
        p.lx = p.lyaw;
    }
    let fx = p.lx.sin();
    let fz = p.lx.cos();
    let up = -(mx * fx + mz * fz);
    let side = mx * fz - mz * fx;
    let tx = nz;
    let tz = -nx;
    let gripping = p.timer > 0;
    if gripping {
        p.timer -= 1;
    }
    if cmd.jump && !gripping {
        off_wall(p, nx * WALL_KICK_OUT + tx * side * WALL_SPEED, WALL_KICK_UP, nz * WALL_KICK_OUT + tz * side * WALL_SPEED);
        p.timer = ticks(WALL_KICK_SETTLE);
        return EV_JUMP;
    }
    let k = (16.0 * dt).min(1.0);
    let mut vt = p.vx * tx + p.vz * tz;
    vt += (side * WALL_SPEED - vt) * k;
    p.vy += (up * WALL_SPEED - p.vy) * k;
    p.vx = tx * vt;
    p.vz = tz * vt;
    let prev_x = p.x;
    let prev_y = p.y;
    let prev_z = p.z;
    p.x += p.vx * dt - nx * WALL_STICK;
    p.z += p.vz * dt - nz * WALL_STICK;
    p.y += p.vy * dt;
    let mut bonked = false;
    if p.vy > 0.0 {
        let ceil = town.ceiling_above(p.x, p.z, prev_y + PLAYER_HEIGHT - 0.05);
        if p.y + PLAYER_HEIGHT > ceil {
            p.y = ceil - PLAYER_HEIGHT;
            p.vy = 0.0;
            bonked = true;
        }
    }
    let mut contacts = Contacts::default();
    let mut xz = XZ::default();
    let mut pos = XZ { x: p.x, z: p.z };
    town.collide_body(&mut pos, p.y, prev_y.min(p.y), PLAYER_RADIUS, PLAYER_HEIGHT, Some(&mut xz), Some(&mut contacts));
    p.x = pos.x;
    p.z = pos.z;
    let mut best: i32 = -1;
    let mut facing = 0.2;
    for c in 0..contacts.n {
        let d = contacts.nx[c] * nx + contacts.nz[c] * nz;
        if d > facing {
            facing = d;
            best = c as i32;
        }
    }
    if best < 0 {
        off_wall(p, p.vx, p.vy, p.vz);
        return EV_FALL_OFF;
    }
    let went = ((p.x - prev_x) * tx + (p.z - prev_z) * tz) / dt;
    if went.abs() < vt.abs() {
        vt = went;
        p.vx = tx * vt;
        p.vz = tz * vt;
    }
    let b = best as usize;
    nx = contacts.nx[b];
    nz = contacts.nz[b];
    let top = contacts.top[b];
    p.lyaw = nx.atan2(nz);
    p.yaw += wrap_angle((-nx).atan2(-nz) - p.yaw);

    if bonked && up > 0.2 && slab_hop(town, p) {
        return EV_CLIMB;
    }
    let highest = top - STEP_UP - 0.01;
    if p.y > highest {
        p.y = highest;
        if p.vy > 0.0 {
            p.vy = 0.0;
        }
    }
    if up > 0.2 && top - p.y <= WALL_TOP_REACH {
        if ledge_grab(town, p, cmd, &contacts, WALL_TOP_REACH, f64::NEG_INFINITY) {
            return EV_CLIMB;
        }
        if p.y >= highest - 1e-4 {
            off_wall(p, -nx * 3.0, WALL_KICK_UP, -nz * 3.0);
            return EV_JUMP;
        }
    }
    let floor = town.ground_height(p.x, p.z, prev_y.max(p.y));
    if p.y <= floor {
        p.y = floor;
        if p.vy < 0.0 {
            p.vy = 0.0;
        }
        if up < -0.2 {
            p.mode = mode::FOOT;
            p.veh = -1;
            p.vy = 0.0;
            p.grounded = true;
            p.coyote = COYOTE_STEPS;
            p.timer = 0;
            return 0;
        }
    }
    p.grounded = false;
    p.coyote = 0;
    0
}

/// How far (x, z) is from a car's body (0 touching or inside it).
fn obb_gap(c: &CarPose, x: f64, z: f64) -> f64 {
    let cs = c.yaw.cos();
    let sn = c.yaw.sin();
    let dx = x - c.x;
    let dz = z - c.z;
    let ex = (dx * cs - dz * sn).abs() - c.half_w;
    let ez = (dx * sn + dz * cs).abs() - c.half_l;
    ex.max(0.0).hypot(ez.max(0.0))
}

fn nearest_car(world: &impl WorldView, x: f64, z: f64, reach: f64) -> Option<SeenCar> {
    let mut best: Option<SeenCar> = None;
    let mut best_d = f64::INFINITY;
    world.cars(x, z, 6.0, &mut |c| {
        if c.wreck {
            return;
        }
        let cp = &c.pose;
        if !circle_obb(x, z, PLAYER_RADIUS + reach, cp.x, cp.z, cp.yaw, cp.half_w, cp.half_l, None) {
            return;
        }
        let d = (cp.x - x).powi(2) + (cp.z - z).powi(2);
        if d < best_d {
            best_d = d;
            best = Some(*c);
        }
    });
    best
}

fn enter_ride(p: &mut PlayerMotion, m: i32, veh: i32, lx: f64, ly: f64, lz: f64, plat_yaw: f64) {
    p.mode = m;
    p.veh = veh;
    p.lx = lx;
    p.ly = ly;
    p.lz = lz;
    p.vx = 0.0;
    p.vy = 0.0;
    p.vz = 0.0;
    p.lyaw = wrap_angle(p.yaw - plat_yaw);
    p.grounded = true;
    p.timer = 0;
    p.coyote = 0;
}

// ---------------------------------------------------------------- riding a roof
/// Is (x, z) over car `c`'s roof, at most `edge` past its rim?
fn over_roof(c: &CarPose, x: f64, z: f64, edge: f64) -> bool {
    let cs = c.yaw.cos();
    let sn = c.yaw.sin();
    let dx = x - c.x;
    let dz = z - c.z;
    (dx * cs - dz * sn).abs() <= c.half_w + edge && (dx * sn + dz * cs).abs() <= c.half_l + edge
}

fn ride_control(p: &mut PlayerMotion, cmd: &InputLike, pl_yaw: f64, dt: f64) -> u32 {
    let mut mx = cmd.mx / 100.0;
    let mut mz = cmd.mz / 100.0;
    let settling = p.timer > 0;
    if settling {
        p.timer -= 1;
        mx = 0.0;
        mz = 0.0;
    }
    let ml = mx.hypot(mz);
    if ml > 1.0 {
        mx /= ml;
        mz /= ml;
    }
    let c = pl_yaw.cos();
    let s = pl_yaw.sin();
    let lmx = mx * c - mz * s;
    let lmz = mx * s + mz * c;
    let speed = (if cmd.sprint { RUN_SPEED } else { WALK_SPEED }) * 0.8;
    let k = (if p.grounded { 16.0 } else { 5.0 } * dt).min(1.0);
    p.vx += (lmx * speed - p.vx) * k;
    p.vz += (lmz * speed - p.vz) * k;
    if cmd.fire || cmd.nade || p.charge > 0 || p.weapon != weapon::FISTS {
        turn_local_toward(p, cmd.aim - pl_yaw, 20.0 * dt);
    } else if ml > 0.1 {
        turn_local_toward(p, lmx.atan2(lmz), 14.0 * dt);
    }
    if cmd.jump && p.grounded && !settling {
        p.vy = JUMP_VELOCITY;
        p.grounded = false;
        return EV_JUMP;
    }
    0
}

/// Leave a platform posed at `pl` (yaw cos `c`, sin `s`): back to world space with its velocity added.
fn dismount(p: &mut PlayerMotion, pl: &CarPose, c: f64, s: f64, hop: bool) -> u32 {
    let wvx = pl.vx + p.vx * c + p.vz * s;
    let wvz = pl.vz - p.vx * s + p.vz * c;
    p.mode = mode::FOOT;
    p.veh = -1;
    p.vx = wvx;
    p.vz = wvz;
    p.grounded = false;
    p.timer = 0;
    p.coyote = 0;
    if hop {
        p.vy = JUMP_VELOCITY * 0.6;
        let side = if p.lx >= 0.0 { 1.0 } else { -1.0 };
        p.vx += c * side * 4.0;
        p.vz -= s * side * 4.0;
    }
    EV_FALL_OFF
}

fn step_riding(ctx: &SimCtx, p: &mut PlayerMotion, cmd: &InputLike, world: &impl WorldView) -> u32 {
    let dt = ctx.dt;
    let Some(pl) = platform_of(p, world) else {
        p.mode = mode::FOOT;
        p.veh = -1;
        p.grounded = false;
        return EV_FALL_OFF;
    };
    let mut ev = ride_control(p, cmd, pl.yaw, dt);
    let c = pl.yaw.cos();
    let s = pl.yaw.sin();
    p.vy -= GRAVITY * dt;
    p.lx += p.vx * dt;
    p.lz += p.vz * dt;
    p.ly += p.vy * dt;
    if p.ly <= pl.roof {
        if !p.grounded {
            ev |= EV_LAND;
        }
        p.ly = pl.roof;
        p.vy = 0.0;
        p.grounded = true;
    }
    let w = local_to_world(&pl, p.lx, p.lz);
    p.x = w.x;
    p.z = w.z;
    p.y = p.ly;
    p.yaw += wrap_angle(pl.yaw + p.lyaw - p.yaw);
    let off_x = p.lx.abs() > pl.half_w + 0.15;
    let off_z = p.lz.abs() > pl.half_l + 0.15;
    if off_x || off_z || cmd.use_ {
        return ev | dismount(p, &pl, c, s, cmd.use_ && !off_x && !off_z);
    }
    ev
}

// ---------------------------------------------------------------- riding a train
fn step_train(ctx: &SimCtx, p: &mut PlayerMotion, cmd: &InputLike) -> u32 {
    let dt = ctx.dt;
    let Some(veh) = idx(p.veh).filter(|&v| v < TRAIN_SLOTS) else {
        p.mode = mode::FOOT;
        p.veh = -1;
        p.grounded = false;
        return EV_FALL_OFF;
    };
    let mut slot = veh;
    let mut i = slot % TRAIN_CARS;
    let mut pl = CarPose::default();
    train_car_pose(slot, ctx.time, &mut pl);
    let mut lz = car_local_z(slot, p.lz);

    let mut ev = ride_control(p, cmd, pl.yaw, dt);
    p.vy -= GRAVITY * dt;
    p.lx += p.vx * dt;
    lz += p.vz * dt;
    p.ly += p.vy * dt;

    let dir: i32 = if lz > pl.half_l { -1 } else if lz < -pl.half_l { 1 } else { 0 };
    let ni = i as i32 + dir;
    if dir != 0 && ni >= 0 && (ni as usize) < TRAIN_CARS {
        let mut npl = CarPose::default();
        train_car_pose((slot as i32 + dir) as usize, ctx.time, &mut npl);
        let w = local_to_world(&pl, p.lx, lz);
        let l = world_to_local(&npl, w.x, w.z);
        let over_here = lz.abs() - pl.half_l;
        let over_there = (if dir < 0 { -l.z } else { l.z }) - npl.half_l;
        if over_here - over_there > TRAIN_COUPLE_HYST {
            let d = wrap_angle(pl.yaw - npl.yaw);
            let cd = d.cos();
            let sd = d.sin();
            let vx = p.vx * cd + p.vz * sd;
            p.vz = -p.vx * sd + p.vz * cd;
            p.vx = vx;
            p.lyaw = wrap_angle(p.lyaw + d);
            p.lx = l.x;
            lz = l.z;
            slot = (slot as i32 + dir) as usize;
            i = (i as i32 + dir) as usize;
            p.veh = slot as i32;
            train_car_pose(slot, ctx.time, &mut pl);
            ev |= EV_COUPLE;
        }
    }

    if i == 0 {
        for o in &LOCO_OBSTACLES {
            if p.ly >= o.top {
                continue;
            }
            let dx = p.lx - o.x;
            let dz = lz - o.z;
            let rr = o.r + PLAYER_RADIUS;
            let d2 = dx * dx + dz * dz;
            if d2 >= rr * rr {
                continue;
            }
            let bx = if dx.abs() < 0.1 { if dx < 0.0 { -0.1 } else { 0.1 } } else { dx };
            let d = (bx * bx + dz * dz).sqrt();
            let nx = bx / d;
            let nz = dz / d;
            p.lx = o.x + nx * rr;
            lz = o.z + nz * rr;
            let vn = p.vx * nx + p.vz * nz;
            if vn < 0.0 {
                p.vx -= vn * nx;
                p.vz -= vn * nz;
            }
        }
    }

    let sx = p.lx.abs() - pl.half_w;
    let ez = lz.abs() - pl.half_l;
    let coupled = if lz > 0.0 { i > 0 } else { i < TRAIN_CARS - 1 };
    let mut under = sx <= TRAIN_EDGE && ez <= if coupled { TRAIN_BRIDGE } else { TRAIN_EDGE };
    if !under && coupled && ez > 0.0 && ez <= TRAIN_BRIDGE {
        let mut npl = CarPose::default();
        train_car_pose(if lz > 0.0 { slot - 1 } else { slot + 1 }, ctx.time, &mut npl);
        let w = local_to_world(&pl, p.lx, lz);
        let l = world_to_local(&npl, w.x, w.z);
        under = l.x.abs() - npl.half_w <= TRAIN_EDGE;
    }
    if p.ly <= pl.roof && under {
        if !p.grounded {
            ev |= EV_LAND;
        }
        p.ly = pl.roof;
        p.vy = 0.0;
        p.grounded = true;
    }

    let w = local_to_world(&pl, p.lx, lz);
    p.x = w.x;
    p.z = w.z;
    p.y = p.ly;
    p.yaw += wrap_angle(pl.yaw + p.lyaw - p.yaw);

    let lost = (p.ly <= pl.roof && !under) || sx > TRAIN_AIR_REACH || (!coupled && ez > TRAIN_AIR_REACH);
    if lost || cmd.use_ {
        if !cmd.use_ {
            if sx > 0.0 && sx < PLAYER_RADIUS + 0.05 {
                let sg = if p.lx >= 0.0 { 1.0 } else { -1.0 };
                p.vx = sg * (sg * p.vx).max(TRAIN_DISMOUNT_PUSH);
            }
            if !coupled && ez > 0.0 && ez < PLAYER_RADIUS + 0.05 {
                let sg = if lz >= 0.0 { 1.0 } else { -1.0 };
                p.vz = sg * (sg * p.vz).max(TRAIN_DISMOUNT_PUSH);
            }
        }
        p.lz = train_u(slot, lz);
        return ev | dismount(p, &pl, pl.yaw.cos(), pl.yaw.sin(), cmd.use_ && !lost);
    }
    p.lz = train_u(slot, lz);
    ev
}

// ---------------------------------------------------------------- hiding in a trash can
fn step_hidden(town: &Town, ctx: &SimCtx, p: &mut PlayerMotion, cmd: &InputLike) -> u32 {
    let Some(b) = idx(p.veh).and_then(|i| town.city.bins.get(i)).copied() else {
        p.mode = mode::FOOT;
        p.veh = -1;
        p.grounded = false;
        return EV_UNHIDE;
    };
    p.x = b.x;
    p.z = b.z;
    p.y = b.y;
    p.vx = 0.0;
    p.vy = 0.0;
    p.vz = 0.0;
    p.grounded = true;
    turn_toward(p, cmd.aim, 20.0 * ctx.dt);
    if !cmd.use_ && !cmd.jump && !cmd.fire && !(cmd.nade && p.ammo4 > 0) {
        return 0;
    }
    let toward = if cmd.mx.hypot(cmd.mz) > 10.0 { cmd.mx.atan2(cmd.mz) } else { cmd.aim };
    leave_bin(p, &b, toward.sin(), toward.cos(), BIN_HOP_SPEED, BIN_HOP_UP, BIN_R + 0.05);
    EV_UNHIDE
}

/// Out of trash can `b` over its rim, `edge` m from its middle along (dx, dz), flung that way at `speed` and up at `vy`.
pub fn leave_bin(p: &mut PlayerMotion, b: &crate::sim::town::BinSpot, dx: f64, dz: f64, speed: f64, vy: f64, edge: f64) {
    p.mode = mode::FOOT;
    p.veh = -1;
    p.x = b.x + dx * edge;
    p.z = b.z + dz * edge;
    p.y = b.top;
    p.vx = dx * speed;
    p.vz = dz * speed;
    p.vy = vy;
    p.grounded = false;
    p.coyote = 0;
}

// ---------------------------------------------------------------- down the sewer
/// The `stench` at which a breath is used up.
pub const SEWER_AIR: i32 = (SEWER_AIR_S * TICK_RATE) as i32 * SEWER_AIR_REFILL;
/// Seconds of breath left (SEWER_AIR_S: a full one).
pub fn air_left(stench: i32) -> f64 {
    (f64::from(SEWER_AIR) - f64::from(stench)) / (f64::from(SEWER_AIR_REFILL) * TICK_RATE)
}
/// Breath enough for a dive.
pub fn can_dive(p: &PlayerMotion) -> bool {
    p.stench <= SEWER_AIR - ticks(SEWER_AIR_MIN_S) * SEWER_AIR_REFILL
}

fn into_sewer(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, i: usize) -> u32 {
    let Some(m) = town.sewer.manholes.get(i) else { return 0 };
    p.mode = mode::SEWER;
    p.veh = m.edge as i32;
    p.lx = m.s;
    p.lz = i as f64;
    p.ly = 0.0;
    p.x = m.x;
    p.z = m.z;
    p.y = SEWER_Y;
    p.vx = 0.0;
    p.vy = 0.0;
    p.vz = 0.0;
    p.grounded = true;
    p.coyote = 0;
    p.charge = 0;
    p.timer = ticks(SEWER_SETTLE);
    ctx.hole = i as i32;
    EV_SEWER
}

fn climb_out(ctx: &mut SimCtx, p: &mut PlayerMotion, m: &crate::sim::sewer::ManholeSpot, i: f64, mx: f64, mz: f64) -> u32 {
    let toward = if mx * mx + mz * mz > 0.09 { mx.atan2(mz) } else { p.yaw };
    p.mode = mode::FOOT;
    p.veh = -1;
    p.x = m.x;
    p.z = m.z;
    p.y = 0.05;
    p.vx = toward.sin() * SEWER_POP_SPEED;
    p.vz = toward.cos() * SEWER_POP_SPEED;
    p.vy = SEWER_POP_UP;
    p.lx = 0.0;
    p.ly = 0.0;
    p.lz = 0.0;
    p.grounded = false;
    p.coyote = 0;
    p.timer = 0;
    ctx.hole = i as i32;
    if p.stench >= SEWER_AIR {
        p.mode = mode::KNOCKED;
        p.timer = ticks(SEWER_GASP_DAZE);
    }
    EV_UNSEWER
}

fn next_manhole(town: &Town, edge: usize, s: f64, dir: f64) -> i32 {
    let Some(on) = town.sewer.on_edge.get(edge) else { return -1 };
    let ms = &town.sewer.manholes;
    if dir > 0.0 {
        for &k in on {
            if ms[k as usize].s > s + 1e-3 {
                return k as i32;
            }
        }
    } else {
        for j in (0..on.len()).rev() {
            if ms[on[j] as usize].s < s - 1e-3 {
                return on[j] as i32;
            }
        }
    }
    -1
}

fn step_sewer(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, cmd: &InputLike) -> u32 {
    use crate::sim::geom::LinePoint;
    let dt = ctx.dt;
    let roads = &town.city.roads.edges;
    let manholes = &town.sewer.manholes;
    let here_i = if p.lz >= 0.0 && p.lz.fract() == 0.0 && (p.lz as usize) < manholes.len() { Some(p.lz as usize) } else { None };
    let here = here_i.or(if manholes.is_empty() { None } else { Some(0) }).map(|i| manholes[i]);
    let veh = idx(p.veh);
    let mut e_i = veh.filter(|&v| v < roads.len());
    let lost = match (e_i, veh, here) {
        (Some(_), Some(v), Some(_)) => !town.sewer.piped[v],
        _ => true,
    };
    if lost {
        let fallback = here.unwrap_or(crate::sim::sewer::ManholeSpot { x: p.x, z: p.z, edge: 0, s: 0.0, yaw: 0.0 });
        let lzv = p.lz;
        return climb_out(ctx, p, &fallback, lzv, 0.0, 0.0);
    }
    let here = here.unwrap_or_default();
    let mut mx = cmd.mx / 100.0;
    let mut mz = cmd.mz / 100.0;
    let ml = mx.hypot(mz);
    if ml > 1.0 {
        mx /= ml;
        mz /= ml;
    }
    let settling = p.timer > 0;
    if settling {
        p.timer -= 1;
    }
    let gasping = p.stench >= SEWER_AIR;
    if gasping {
        p.ly = 1.0;
    }
    let stick = ml > 0.3 && !settling;
    let mut pipe = LinePoint::default();
    let mut e = &roads[e_i.unwrap_or(0)];
    e.line_at(p.lx, &mut pipe);
    let mut along = if stick { (mx * pipe.dx + mz * pipe.dz) / ml.min(1.0) } else { 0.0 };
    let mut v = p.vx;
    let mut ev = 0u32;

    if v == 0.0 {
        if gasping || ((cmd.use_ || cmd.jump) && !settling) {
            let lzv = p.lz;
            return climb_out(ctx, p, &here, lzv, mx, mz);
        }
        if stick && along.abs() > 0.15 {
            v = crate::sim::consts::js_sign(along) * 2.0;
        }
    }
    if v != 0.0 {
        let mut dir: f64 = if v > 0.0 { 1.0 } else { -1.0 };
        if cmd.use_ || cmd.jump {
            p.ly = 1.0;
        }
        if stick && along * dir < -0.8 {
            v = -v * 0.5;
            dir = -dir;
        }
        let keep_on = stick && p.ly == 0.0;
        let mut target = dir * SEWER_SPEED;
        if !keep_on {
            let next = next_manhole(town, p.veh as usize, p.lx, dir);
            if next >= 0 {
                target = dir * SEWER_SPEED.min(1.5 + (SEWER_ACCEL * (manholes[next as usize].s - p.lx).abs()).sqrt());
            }
        }
        v += clamp(target - v, -SEWER_ACCEL * dt, SEWER_ACCEL * dt);

        let mut s = p.lx;
        let mut step = v * dt;
        for _guard in 0..8 {
            let s1 = s + step;
            let mut stopped = false;
            let on = &town.sewer.on_edge[p.veh as usize];
            for j in 0..on.len() {
                let k = on[if dir > 0.0 { j } else { on.len() - 1 - j }] as usize;
                let ms = manholes[k].s;
                let passed = if dir > 0.0 { ms > s + 1e-3 && ms <= s1 } else { ms < s - 1e-3 && ms >= s1 };
                if passed {
                    ctx.rattled.push(k as u32);
                    p.lz = k as f64;
                    if !keep_on {
                        s = ms;
                        stopped = true;
                        break;
                    }
                }
            }
            if stopped {
                if p.ly == 1.0 {
                    p.lx = s;
                    let lzv = p.lz;
                    let m = manholes[p.lz as usize];
                    return ev | climb_out(ctx, p, &m, lzv, mx, mz);
                }
                v = 0.0;
                p.timer = ticks(SEWER_SETTLE);
                ev |= EV_ARRIVE;
                break;
            }
            if s1 >= 0.0 && s1 <= e.len {
                s = s1;
                break;
            }
            let node = if s1 > e.len { e.b } else { e.a };
            let over = if s1 > e.len { s1 - e.len } else { -s1 };
            e.line_at(if s1 > e.len { e.len } else { 0.0 }, &mut pipe);
            let ne = town.next_pipe(node, p.veh as usize, pipe.dx * dir, pipe.dz * dir, if stick { mx } else { 0.0 }, if stick { mz } else { 0.0 });
            if ne as i32 == p.veh {
                v = -v;
                s = if s1 > e.len { e.len - over } else { over };
                break;
            }
            p.veh = ne as i32;
            e_i = Some(ne);
            e = &roads[ne];
            let from_a = e.a == node;
            dir = if from_a { 1.0 } else { -1.0 };
            v = dir * v.abs();
            s = if from_a { 0.0 } else { e.len };
            step = dir * over;
            if stick {
                e.line_at(s, &mut pipe);
                along = (mx * pipe.dx + mz * pipe.dz) / ml.min(1.0);
            }
        }
        let _ = along;
        p.lx = clamp(s, 0.0, e.len);
        p.vx = v;
    }
    let _ = e_i;

    e.line_at(p.lx, &mut pipe);
    p.x = pipe.x;
    p.z = pipe.z;
    p.y = SEWER_Y;
    p.vy = 0.0;
    p.vz = 0.0;
    p.grounded = true;
    if p.vx != 0.0 {
        let sg = crate::sim::consts::js_sign(p.vx);
        turn_toward(p, (pipe.dx * sg).atan2(pipe.dz * sg), 12.0 * dt);
    }
    ev
}

// ---------------------------------------------------------------- a seagull
fn step_gull(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, cmd: &InputLike, world: &impl WorldView) -> u32 {
    let dt = ctx.dt;
    let mut ev = 0u32;
    if p.cd > 0 {
        p.cd -= 1;
    }
    let dazed = p.timer > 0;
    if dazed {
        p.timer -= 1;
        p.vy -= 12.0 * dt;
        let f = (1.0 - 1.5 * dt).max(0.0);
        p.vx *= f;
        p.vz *= f;
        p.yaw += 9.0 * dt;
    } else {
        let mut mx = cmd.mx / 100.0;
        let mut mz = cmd.mz / 100.0;
        let ml = mx.hypot(mz);
        if ml > 1.0 {
            mx /= ml;
            mz /= ml;
        }
        let k = (GULL_ACCEL * dt).min(1.0);
        p.vx += (mx * GULL_SPEED - p.vx) * k;
        p.vz += (mz * GULL_SPEED - p.vz) * k;
        let up = if cmd.jump { GULL_CLIMB } else if cmd.sprint { -GULL_DIVE } else { 0.0 };
        p.vy += (up - p.vy) * (5.0 * dt).min(1.0);
        if p.vx.hypot(p.vz) > 1.5 {
            turn_toward(p, p.vx.atan2(p.vz), 5.0 * dt);
        } else {
            turn_toward(p, cmd.aim, 3.0 * dt);
        }
    }
    let prev_y = p.y;
    p.x += p.vx * dt;
    p.z += p.vz * dt;
    p.y += p.vy * dt;
    let lim = MAP_HALF - 3.0;
    if p.x.abs() > lim {
        p.x = clamp(p.x, -lim, lim);
        p.vx = 0.0;
    }
    if p.z.abs() > lim {
        p.z = clamp(p.z, -lim, lim);
        p.vz = 0.0;
    }
    let mut xz = XZ::default();
    let mut pos = XZ { x: p.x, z: p.z };
    let hit = town.collide_body(&mut pos, p.y - 0.25, prev_y.max(p.y) - 0.25, GULL_R, 0.5, Some(&mut xz), None);
    p.x = pos.x;
    p.z = pos.z;
    if hit {
        let nl = xz.x.hypot(xz.z);
        if nl > 0.0 {
            let nx = xz.x / nl;
            let nz = xz.z / nl;
            let vn = p.vx * nx + p.vz * nz;
            if vn < 0.0 {
                p.vx -= vn * nx;
                p.vz -= vn * nz;
            }
        }
        if !dazed {
            p.vy = p.vy.max(GULL_CLIMB);
        }
    }
    if p.vy > 0.0 {
        let ceil = town.ceiling_above(p.x, p.z, prev_y + 0.3);
        if p.y + 0.3 > ceil {
            p.y = ceil - 0.3;
            p.vy = 0.0;
        }
    }
    let floor = town.ground_height(p.x, p.z, prev_y.max(p.y) - 0.25);
    let low = floor + if dazed { 0.25 } else { GULL_CLEAR };
    if p.y < low {
        if p.vy < 0.0 || p.y < floor + 0.25 {
            p.y = low;
        } else {
            p.y += (low - p.y) * (10.0 * dt).min(1.0);
        }
        if p.vy < 0.0 {
            p.vy = if dazed { -p.vy * 0.3 } else { 0.0 };
        }
    }
    if p.y > GULL_CEIL {
        p.y = GULL_CEIL;
        if p.vy > 0.0 {
            p.vy = 0.0;
        }
    }
    p.grounded = false;
    if dazed {
        return ev;
    }
    if cmd.fire && p.cd == 0 {
        p.cd = ticks(GULL_POOP_S);
        ctx.poop = Some(GrenadeLike { x: p.x, y: p.y - 0.25, z: p.z, vx: p.vx * 0.8, vy: p.vy.min(0.0) - 1.5, vz: p.vz * 0.8 });
        ev |= EV_POOP;
    }
    if cmd.use_ {
        if p.veh >= 0 {
            ctx.dropped = Some((GrenadeLike { x: p.x, y: p.y - 0.35, z: p.z, vx: p.vx * 0.8, vy: p.vy.min(0.0), vz: p.vz * 0.8 }, p.veh));
            p.veh = -1;
            ev |= EV_DROP;
        } else if let Some(pk) = world.snatch(p.x, p.y, p.z) {
            p.veh = pk.kind;
            ctx.snatched = pk.id as i32;
            ev |= EV_SNATCH;
        }
    }
    ev
}

/// Can loot at (x, y, z) be snatched by a gull at (gx, gy, gz)?
pub fn in_snatch_reach(gx: f64, gy: f64, gz: f64, x: f64, y: f64, z: f64, r: f64) -> bool {
    (gx - x).powi(2) + (gz - z).powi(2) <= r * r && gy - y <= GULL_SNATCH_DOWN && gy - y >= -0.5
}

// ---------------------------------------------------------------- droppings, dropped loot
/// A dropping falls in steps of this many seconds.
pub const DROP_SUBSTEP: f64 = 1.0 / 60.0;

/// One step of something a gull let go of, falling. Returns 1 once it lands on a floor, 2 if it hit a wall, 0 still falling.
pub fn step_drop(town: &Town, d: &mut GrenadeLike, dt: f64) -> i32 {
    let prev_y = d.y;
    d.vy -= GRAVITY * dt;
    d.x += d.vx * dt;
    d.y += d.vy * dt;
    d.z += d.vz * dt;
    let yq = prev_y.max(d.y);
    let mut g = XZ { x: d.x, z: d.z };
    let mut hit = 0;
    if town.collide_body(&mut g, d.y, yq, 0.1, 0.2, None, None) {
        d.x = g.x;
        d.z = g.z;
        d.vx = 0.0;
        d.vz = 0.0;
        hit = 2;
    }
    let floor = town.ground_height(d.x, d.z, yq);
    if d.y <= floor {
        d.y = floor;
        d.vy = 0.0;
        return 1;
    }
    hit
}

/// Where something let go of at `d` lands (and after how many seconds).
pub fn drop_landing(town: &Town, d: &GrenadeLike) -> (GrenadeLike, f64) {
    let mut s = *d;
    let mut t = 0.0;
    while t < 6.0 {
        t += DROP_SUBSTEP;
        if step_drop(town, &mut s, DROP_SUBSTEP) == 1 {
            break;
        }
    }
    (s, t)
}

// ---------------------------------------------------------------- driving
/// How far the front wheels turn at full lock (rad), rolling at `vf` (m/s).
pub fn steer_lock(vf: f64) -> f64 {
    CAR_STEER_MIN.max(CAR_STEER_MAX / (1.0 + (vf / CAR_STEER_FALL).powi(2)))
}

/// How far the front wheels are turned (rad, + = left).
pub fn wheel_angle(steer: f64, vf: f64, vl: f64, yaw_rate: f64, axle: f64) -> f64 {
    let mut d = steer * steer_lock(vf);
    if vf > 1.0 {
        let tail = (vl - yaw_rate * axle).atan2(vf);
        let past = (tail.abs() - CAR_COUNTER_FROM).max(0.0) * crate::sim::consts::js_sign(tail);
        d += CAR_COUNTER * past * ((vf - 1.0) / 4.0).min(1.0);
    }
    clamp(d, -CAR_STEER_MAX, CAR_STEER_MAX)
}

fn tyre(w: f64, u: f64, limit: f64) -> f64 {
    let s = w.abs() / (u.abs().max(CAR_SLIP_REF) * CAR_SLIP_PEAK);
    let c = (2.0 * s) / (1.0 + s * s);
    (if w > 0.0 { -limit } else { limit }) * if s <= 1.0 { c } else { CAR_TYRE_TAIL + (1.0 - CAR_TYRE_TAIL) * c }
}

fn step_driving(town: &Town, ctx: &mut SimCtx, p: &mut PlayerMotion, cmd: &InputLike, world: &impl WorldView) -> u32 {
    let mut ev = 0u32;
    let ty = CAR_TYPES.get(world.car_kind(p.veh)).copied().unwrap_or(CAR_TYPES[0]);
    if cmd.use_ {
        return exit_car(p, ty.half_w);
    }
    let sub = CAR_SUBSTEPS;
    let dt = ctx.dt / sub as f64;
    let throttle = clamp(cmd.throttle / 100.0, -1.0, 1.0);
    let steer_in = clamp(-cmd.steer / 100.0, -1.0, 1.0);
    let handbrake = cmd.jump;
    let airborne = p.y > 0.01 || p.vy > 0.0;
    let mut obstacles: SmallVec<[SeenCar; 12]> = SmallVec::new();
    world.cars(p.x, p.z, 9.0, &mut |c| obstacles.push(*c));
    let mut poles: SmallVec<[u32; 8]> = SmallVec::new();
    world.poles(p.x, p.z, ty.half_l + POLE_R + p.vx.hypot(p.vz) * ctx.dt + 1.0, &mut poles);
    let mut peds: SmallVec<[SeenNpc; 8]> = SmallVec::new();
    world.npcs(p.x, p.z, ty.half_l + NPC_HIT_R + p.vx.hypot(p.vz) * ctx.dt + 1.0, ctx.time, &mut peds);
    peds.sort_by_key(|n| n.key);
    let a = ty.axle;
    let k2 = a * a;

    let vf0 = p.vx * p.yaw.sin() + p.vz * p.yaw.cos();
    let mut drive = 0.0;
    let mut brake = 0.0;
    if throttle > 0.0 {
        if vf0 < -0.5 {
            brake = throttle;
        } else {
            drive = throttle;
        }
        p.timer = 0;
    } else if throttle < 0.0 {
        if vf0 > 0.5 {
            brake = -throttle;
            p.timer = CAR_REVERSE_HOLD;
        } else if p.timer > 0 {
            brake = -throttle;
            p.timer -= 1;
        } else {
            drive = throttle;
        }
    } else {
        p.timer = 0;
    }

    let mut xz = XZ::default();
    let mut n = Pen::default();
    let mut pn = Pen::default();
    for i in 0..sub {
        let fx = p.yaw.sin();
        let fz = p.yaw.cos();
        let lxv = p.yaw.cos();
        let lzv = -p.yaw.sin();
        let vf = p.vx * fx + p.vz * fz;
        let vl = p.vx * lxv + p.vz * lzv;

        if !airborne {
            let winding = steer_in * p.steer >= 0.0 && steer_in.abs() > p.steer.abs();
            let rate = (if winding { CAR_STEER_WIND } else { CAR_STEER_RETURN }) * dt;
            p.steer += clamp(steer_in - p.steer, -rate, rate);
            let delta = wheel_angle(p.steer, vf, vl, p.yaw_rate, a);
            let cd = delta.cos();
            let sd = delta.sin();

            let mut want_f = 0.0;
            let want_r;
            if drive > 0.0 {
                want_r = ty.accel * drive * (1.0 - (vf / ty.max_speed).powi(2)).max(0.0);
            } else if drive < 0.0 {
                want_r = ty.accel * 0.6 * drive * (1.0 - (vf / CAR_REVERSE_SPEED).powi(2)).max(0.0);
            } else {
                let stop = (if brake > 0.0 { CAR_BRAKE * brake } else { CAR_COAST }).min(vf.abs() / dt) * if vf > 0.0 { -1.0 } else { 1.0 };
                let front = if brake > 0.0 { CAR_BRAKE_FRONT } else { 0.0 };
                want_f = stop * front;
                want_r = stop * (1.0 - front);
            }
            let shift = clamp(want_f + want_r, -CAR_BRAKE, CAR_BRAKE) * CAR_LOAD_SHIFT;
            let lim_f = CAR_MU_FRONT * ty.grip * (0.5 * GRAVITY - shift);
            let lim_r = CAR_MU_REAR * ty.grip * (0.5 * GRAVITY + shift) * if handbrake { CAR_HANDBRAKE_GRIP } else { 1.0 };

            let vl_f = vl + p.yaw_rate * a;
            let u_f = vf * cd + vl_f * sd;
            let w_f = vl_f * cd - vf * sd;
            let cap_f = (0.5 * w_f.abs()) / dt;
            let mut lat_f = clamp(tyre(w_f, u_f, lim_f), -cap_f, cap_f);
            let mut lon_f = want_f;
            let e_f = (lon_f * CAR_LONG_SHARE).hypot(lat_f) / lim_f;
            if e_f > 1.0 {
                lon_f /= e_f;
                lat_f /= e_f;
            }

            let vl_r = vl - p.yaw_rate * a;
            let mut lon_r;
            let mut lat_r;
            if handbrake {
                let sp = vf.hypot(vl_r);
                let push = if sp > 1e-6 { ((0.5 * sp) / dt / lim_r).min(1.0) / sp } else { 0.0 };
                lon_r = -vf * push * lim_r * (CAR_HANDBRAKE_DRAG / CAR_HANDBRAKE_GRIP);
                lat_r = -vl_r * push * lim_r;
            } else {
                let slide = vl_r.abs() / (vf.abs().max(CAR_SLIP_REF) * CAR_SLIP_PEAK) - 1.0;
                let lim = if drive > 0.0 && slide > 0.0 { lim_r * (1.0 - CAR_SPIN_GRIP * drive * slide.min(1.0)) } else { lim_r };
                let cap_r = (0.5 * vl_r.abs()) / dt;
                lat_r = clamp(tyre(vl_r, vf, lim), -cap_r, cap_r);
                lon_r = want_r;
                if (lon_r * CAR_LONG_SHARE).hypot(lat_r) > lim {
                    if drive > 0.0 {
                        lon_r = lon_r.min(lim / CAR_LONG_SHARE);
                        let room = (lim * lim - (lon_r * CAR_LONG_SHARE).powi(2)).max(0.0).sqrt();
                        lat_r = clamp(lat_r, -room, room);
                    } else {
                        let e_r = (lon_r * CAR_LONG_SHARE).hypot(lat_r) / lim;
                        lon_r /= e_r;
                        lat_r /= e_r;
                    }
                }
            }

            let acc_f = lon_f * cd - lat_f * sd + lon_r;
            let acc_l = lon_f * sd + lat_f * cd + lat_r;
            p.vx += (fx * acc_f + lxv * acc_l) * dt;
            p.vz += (fz * acc_f + lzv * acc_l) * dt;
            p.yaw_rate += ((a * (lon_f * sd + lat_f * cd) - a * lat_r) / k2 - CAR_YAW_DAMP * p.yaw_rate) * dt;
        } else {
            p.yaw_rate *= (1.0 - 0.5 * dt).max(0.0);
        }

        p.yaw += p.yaw_rate * dt;
        if airborne {
            p.vy -= GRAVITY * dt;
        }
        p.x += p.vx * dt;
        p.z += p.vz * dt;
        p.y += p.vy * dt;
        if p.y <= 0.0 {
            if p.vy < -4.0 {
                ev |= EV_LAND;
            }
            p.y = 0.0;
            p.vy = if p.vy < -6.0 { -p.vy * 0.3 } else { 0.0 };
        }

        let r = ty.half_w;
        let off = ty.half_l - r;
        let mut crashed = false;
        for sgn in [1.0f64, -1.0] {
            let cx = p.x + p.yaw.sin() * off * sgn;
            let cz = p.z + p.yaw.cos() * off * sgn;
            let mut circ = XZ { x: cx, z: cz };
            let mut hit = p.y < 1.0 && town.collide_circle(&mut circ, 0.0, r, true, Some(&mut xz));
            if !hit && p.y < 1.0 && town.on_ramp(cx, cz) {
                hit = true;
                xz.x = -p.vx;
                xz.z = -p.vz;
                circ.x = cx - p.vx * dt;
                circ.z = cz - p.vz * dt;
            }
            if hit {
                p.x += circ.x - cx;
                p.z += circ.z - cz;
                crashed = bounce(p, xz.x, xz.z, 0.25, off * sgn, k2) || crashed;
            }
            for &pi in &poles {
                if p.y >= 1.0 || !town.pole_contact(cx, cz, r, pi, p.vx, p.vz, &mut pn) || ctx.knocked.iter().any(|k| k.i == pi) {
                    continue;
                }
                let vn = p.vx * pn.x + p.vz * pn.z;
                if vn <= -POLE_KNOCK_SPEED {
                    ctx.knocked.push(PoleKnock { i: pi, fall: pole_fall(p.vx, p.vz, pn.x, pn.z) });
                    let loss = (-vn).min(POLE_KNOCK_LOSS);
                    p.vx += pn.x * loss;
                    p.vz += pn.z * loss;
                    p.yaw_rate += (CAR_HIT_SPIN * off * sgn * loss * (pn.x * p.yaw.cos() - pn.z * p.yaw.sin())) / k2;
                } else {
                    p.x += pn.x * pn.depth;
                    p.z += pn.z * pn.depth;
                    bounce(p, pn.x, pn.z, 0.25, off * sgn, k2);
                }
            }
            for o in &obstacles {
                if o.id == p.veh || p.y > o.pose.roof {
                    continue;
                }
                let op = &o.pose;
                if !circle_obb(cx, cz, r, op.x, op.z, op.yaw, op.half_w, op.half_l, Some(&mut n)) {
                    continue;
                }
                p.x += n.x * n.depth;
                p.z += n.z * n.depth;
                crashed = bounce(p, n.x, n.z, 0.3, off * sgn, k2) || crashed;
            }
        }
        if crashed {
            ev |= EV_CRASH;
        }

        if p.y <= 1.2 {
            for ped in &peds {
                if (ped.y - p.y).abs() > 1.2 || ctx.run_over.iter().any(|h| h.key == ped.key) {
                    continue;
                }
                if !circle_obb(ped.x, ped.z, NPC_HIT_R, p.x, p.z, p.yaw, ty.half_w, ty.half_l, Some(&mut n)) {
                    continue;
                }
                let speed = p.vx.hypot(p.vz);
                let vn = p.vx * n.x + p.vz * n.z;
                if speed < RUN_OVER_SPEED || vn < RUN_OVER_CLOSING {
                    continue;
                }
                ctx.run_over.push(RunOver {
                    key: ped.key,
                    x: ped.x,
                    y: ped.y,
                    z: ped.z,
                    vx: p.vx * 1.1 + n.x * 4.0,
                    vy: 6.0 + speed * 0.3,
                    vz: p.vz * 1.1 + n.z * 4.0,
                    at: (i + 1) as f64 / sub as f64,
                });
                let loss = vn.min(RUN_OVER_LOSS);
                p.vx -= n.x * loss;
                p.vz -= n.z * loss;
                let arm = (ped.x - p.x) * p.yaw.sin() + (ped.z - p.z) * p.yaw.cos();
                p.yaw_rate -= (CAR_HIT_SPIN * arm * loss * (n.x * p.yaw.cos() - n.z * p.yaw.sin())) / k2;
            }
        }
    }

    let near_track = track_distance(p.x, p.z).abs() < NEAR_TRACK;
    if near_track {
        let mut t = CarPose::default();
        for slot in 0..TRAIN_SLOTS {
            train_car_pose(slot, ctx.time, &mut t);
            let dx = p.x - t.x;
            let dz = p.z - t.z;
            if dx * dx + dz * dz > 100.0 {
                continue;
            }
            if p.y > TRAIN_ROOF {
                continue;
            }
            if !circle_obb(p.x, p.z, ty.half_w + 0.4, t.x, t.z, t.yaw, t.half_w, t.half_l, Some(&mut n)) {
                continue;
            }
            p.vx = t.vx * 1.4 + n.x * 10.0;
            p.vz = t.vz * 1.4 + n.z * 10.0;
            p.vy = 9.0;
            p.y = p.y.max(0.3);
            p.yaw_rate = if n.x * t.vz - n.z * t.vx > 0.0 { 7.0 } else { -7.0 };
            ev |= EV_TRAIN_HIT;
            break;
        }
    }

    let lim = MAP_HALF - 2.0;
    p.x = clamp(p.x, -lim, lim);
    p.z = clamp(p.z, -lim, lim);
    p.grounded = p.y <= 0.01;
    ev
}

/// A driven car hit something (`n` points away from it) with its circle `arm` m ahead of its middle.
fn bounce(p: &mut PlayerMotion, mut nx: f64, mut nz: f64, restitution: f64, arm: f64, k2: f64) -> bool {
    let nl = nx.hypot(nz);
    if nl < 1e-6 {
        return false;
    }
    nx /= nl;
    nz /= nl;
    let vn = p.vx * nx + p.vz * nz;
    if vn >= 0.0 {
        return false;
    }
    let jx = -(1.0 + restitution) * vn * nx;
    let jz = -(1.0 + restitution) * vn * nz;
    p.vx += jx;
    p.vz += jz;
    p.vx *= 0.85;
    p.vz *= 0.85;
    p.yaw_rate = p.yaw_rate * 0.5 + (CAR_HIT_SPIN * arm * (jx * p.yaw.cos() - jz * p.yaw.sin())) / k2;
    vn < -4.0
}

/// The `car_light` bits of a car its driver just stepped with `cmd`.
pub fn car_lights(p: &PlayerMotion, cmd: &InputLike) -> i32 {
    if p.mode != mode::DRIVING {
        return 0;
    }
    let vf = p.vx * p.yaw.sin() + p.vz * p.yaw.cos();
    let brake = (cmd.throttle < 0.0 && (vf > 0.3 || p.timer > 0)) || (cmd.throttle > 0.0 && vf < -0.3);
    (if brake { car_light::BRAKE } else { 0 }) | (if cmd.throttle < 0.0 && !brake { car_light::REVERSE } else { 0 }) | (if cmd.jump { car_light::HANDBRAKE } else { 0 })
}

fn exit_car(p: &mut PlayerMotion, half_w: f64) -> u32 {
    let lx = p.yaw.cos();
    let lz = -p.yaw.sin();
    p.mode = mode::FOOT;
    p.veh = -1;
    p.x += lx * (half_w + PLAYER_RADIUS + 0.25);
    p.z += lz * (half_w + PLAYER_RADIUS + 0.25);
    p.vx *= 0.35;
    p.vz *= 0.35;
    p.vy = 0.0;
    p.y = p.y.max(0.0);
    p.steer = 0.0;
    p.yaw_rate = 0.0;
    p.timer = 0;
    p.grounded = p.y <= 0.01;
    p.coyote = 0;
    EV_EXIT
}

// ---------------------------------------------------------------- lamp posts
impl Town {
    /// Does a car's circle at (cx, cz), radius `r`, moving at (vx, vz), touch lamp post `i`?
    #[allow(clippy::too_many_arguments)]
    pub fn pole_contact(&self, cx: f64, cz: f64, r: f64, i: u32, vx: f64, vz: f64, out: &mut Pen) -> bool {
        let Some(q) = self.city.poles.get(i as usize) else { return false };
        let dx = cx - q.x;
        let dz = cz - q.z;
        let rr = r + POLE_R;
        let d2 = dx * dx + dz * dz;
        if d2 >= rr * rr {
            return false;
        }
        let d = d2.sqrt();
        if d > 1e-6 {
            out.x = dx / d;
            out.z = dz / d;
        } else {
            let s = {
                let h = vx.hypot(vz);
                if h == 0.0 { 1.0 } else { h }
            };
            out.x = -vx / s;
            out.z = -vz / s;
        }
        out.depth = rr - d;
        true
    }
}

/// Which way a post a car hit falls, as one byte (256ths of a turn, world yaw).
pub fn pole_fall(vx: f64, vz: f64, nx: f64, nz: f64) -> i32 {
    let s = {
        let h = vx.hypot(vz);
        if h == 0.0 { 1.0 } else { h }
    };
    (js_round(((vx / s - nx).atan2(vz / s - nz) / (std::f64::consts::PI * 2.0)) * 256.0) as i64 & 255) as i32
}

/// The world yaw a post falls toward (see `pole_fall`).
pub fn pole_fall_yaw(fall: i32) -> f64 {
    (f64::from(fall) / 256.0) * std::f64::consts::PI * 2.0
}

/// The lamp posts as the server keeps them, for the cars nobody's driving.
pub trait PoleWorld {
    /// The ones standing within `r` of (x, z).
    fn poles(&self, x: f64, z: f64, r: f64, out: &mut SmallVec<[i64; 8]>);
    /// Knock post `i` over, falling `fall`.
    fn knock(&mut self, i: u32, fall: i32);
}

// ---------------------------------------------------------------- driverless cars
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoastPose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vz: f64,
    pub yaw: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoastSpin {
    pub vy: f64,
    pub yaw_rate: f64,
}

/// A car nobody drives: it coasts, slides, flies and lands.
pub fn coast_car(town: &Town, car: &mut CoastPose, kind: usize, body: &mut CoastSpin, dt: f64, poles: Option<&mut dyn PoleWorld>) {
    let fx = car.yaw.sin();
    let fz = car.yaw.cos();
    let lx = car.yaw.cos();
    let lz = -car.yaw.sin();
    let mut vf = car.vx * fx + car.vz * fz;
    let mut vl = car.vx * lx + car.vz * lz;
    let airborne = car.y > 0.01 || body.vy > 0.0;
    if !airborne {
        let drag = 4.0 * dt;
        vf = if vf.abs() <= drag { 0.0 } else { vf - crate::sim::consts::js_sign(vf) * drag };
        vl *= (1.0 - 5.0 * dt).max(0.0);
        body.yaw_rate *= (1.0 - 4.0 * dt).max(0.0);
    } else {
        body.vy -= GRAVITY * dt;
    }
    car.vx = fx * vf + lx * vl;
    car.vz = fz * vf + lz * vl;
    car.yaw += body.yaw_rate * dt;
    car.x += car.vx * dt;
    car.z += car.vz * dt;
    car.y += body.vy * dt;
    if car.y <= 0.0 {
        car.y = 0.0;
        body.vy = if body.vy < -5.0 { -body.vy * 0.3 } else { 0.0 };
    }
    collide_car_static(town, car, kind, Some(body), poles);
}

/// Push a car (two circles along its body) out of the static world; bounce off walls.
pub fn collide_car_static(town: &Town, car: &mut CoastPose, kind: usize, mut body: Option<&mut CoastSpin>, mut poles: Option<&mut dyn PoleWorld>) {
    if car.y > 1.0 {
        return;
    }
    let ty = CAR_TYPES.get(kind).copied().unwrap_or(CAR_TYPES[0]);
    let off = ty.half_l - ty.half_w;
    let mut near: SmallVec<[i64; 8]> = SmallVec::new();
    if let Some(pw) = poles.as_deref() {
        pw.poles(car.x, car.z, ty.half_l + POLE_R, &mut near);
    }
    let mut cn = XZ::default();
    let mut pn = Pen::default();
    for sgn in [1.0f64, -1.0] {
        let cx = car.x + car.yaw.sin() * off * sgn;
        let cz = car.z + car.yaw.cos() * off * sgn;
        let mut cp = XZ { x: cx, z: cz };
        if town.collide_circle(&mut cp, 0.0, ty.half_w, true, Some(&mut cn)) {
            car.x += cp.x - cx;
            car.z += cp.z - cz;
            wall_bounce(car, body.as_deref_mut(), cn.x, cn.z);
        }
        for k in 0..near.len() {
            let i = near[k];
            if i < 0 || !town.pole_contact(cx, cz, ty.half_w, i as u32, car.vx, car.vz, &mut pn) {
                continue;
            }
            let vn = car.vx * pn.x + car.vz * pn.z;
            if vn <= -POLE_KNOCK_SPEED {
                if let Some(pw) = poles.as_deref_mut() {
                    pw.knock(i as u32, pole_fall(car.vx, car.vz, pn.x, pn.z));
                }
                near[k] = -1;
                let loss = (-vn).min(POLE_KNOCK_LOSS);
                car.vx += pn.x * loss;
                car.vz += pn.z * loss;
            } else {
                car.x += pn.x * pn.depth;
                car.z += pn.z * pn.depth;
                wall_bounce(car, body.as_deref_mut(), pn.x, pn.z);
            }
        }
    }
}

fn wall_bounce(car: &mut CoastPose, body: Option<&mut CoastSpin>, mut nx: f64, mut nz: f64) {
    let nl = {
        let h = nx.hypot(nz);
        if h == 0.0 { 1.0 } else { h }
    };
    nx /= nl;
    nz /= nl;
    let vn = car.vx * nx + car.vz * nz;
    if vn < 0.0 {
        car.vx -= 1.3 * vn * nx;
        car.vz -= 1.3 * vn * nz;
        if let Some(b) = body {
            b.yaw_rate *= 0.5;
        }
    }
}

// ---------------------------------------------------------------- grenades
/// A stink bomb flies in sub-steps of this many seconds.
pub const GRENADE_SUBSTEP: f64 = 1.0 / 60.0;
/// Sub-steps from the throw until it goes off.
pub const GRENADE_FUSE_SUBSTEPS: usize = 114; // round(1900 / 1000 / (1/60))
const RELEASE_UP: f64 = 1.3;
const RELEASE_AHEAD: f64 = 0.6;
const BOUNCE_CARRY: f64 = 1.4;

/// Launch state of a stink bomb thrown toward `aim`, wound up to `power` (0..1).
pub fn grenade_launch(p: &PlayerMotion, aim: f64, power: f64) -> GrenadeLike {
    let dx = aim.sin();
    let dz = aim.cos();
    let k = clamp(power, 0.0, 1.0);
    let d = GRENADE_MIN_DIST + (GRENADE_MAX_DIST - GRENADE_MIN_DIST) * k;
    let vy = GRENADE_THROW_UP * (0.8 + 0.4 * k);
    let flight = (vy + (vy * vy + 2.0 * GRAVITY * RELEASE_UP).sqrt()) / GRAVITY;
    let speed = (d - RELEASE_AHEAD).max(0.0) / BOUNCE_CARRY / flight;
    let (bvx, bvz) = if p.mode == mode::DRIVING { (p.vx, p.vz) } else { (0.0, 0.0) };
    GrenadeLike { x: p.x + dx * RELEASE_AHEAD, y: p.y + RELEASE_UP, z: p.z + dz * RELEASE_AHEAD, vx: dx * speed + bvx, vy, vz: dz * speed + bvz }
}

/// Ballistic stink bomb with bounces, against the static map only. Returns how hard it hit (m/s into it), 0 for nothing.
pub fn step_grenade(town: &Town, g: &mut GrenadeLike, dt: f64) -> f64 {
    let sub = if dt > 0.02 { 2 } else { 1 };
    let h = dt / f64::from(sub);
    let mut hit = 0.0f64;
    let mut xz = XZ::default();
    for _ in 0..sub {
        g.vy -= GRAVITY * h;
        let prev_y = g.y;
        g.x += g.vx * h;
        g.y += g.vy * h;
        g.z += g.vz * h;
        let yq = prev_y.max(g.y);
        let mut gp = XZ { x: g.x, z: g.z };
        if town.collide_body(&mut gp, g.y, yq, GRENADE_RADIUS, 2.0 * GRENADE_RADIUS, Some(&mut xz), None) {
            g.x = gp.x;
            g.z = gp.z;
            let nl = {
                let h = xz.x.hypot(xz.z);
                if h == 0.0 { 1.0 } else { h }
            };
            let nx = xz.x / nl;
            let nz = xz.z / nl;
            let vn = g.vx * nx + g.vz * nz;
            if vn < 0.0 {
                g.vx -= 1.6 * vn * nx;
                g.vz -= 1.6 * vn * nz;
                if -vn > hit {
                    hit = -vn;
                }
            }
        }
        if g.vy > 0.0 {
            let ceil = town.ceiling_above(g.x, g.z, prev_y) - GRENADE_RADIUS;
            if g.y > ceil {
                g.y = ceil;
                g.vy = -g.vy * 0.3;
            }
        }
        let floor = town.ground_height(g.x, g.z, yq) + GRENADE_RADIUS;
        if g.y < floor {
            g.y = floor;
            if g.vy < 0.0 {
                if -g.vy > hit {
                    hit = -g.vy;
                }
                g.vy = -g.vy * 0.42;
            }
            if g.vy < 1.0 {
                g.vy = 0.0;
            }
            g.vx *= 0.72;
            g.vz *= 0.72;
        }
    }
    hit
}

/// A stink bomb's whole flight: see `grenade_path`.
#[derive(Debug, Clone)]
pub struct GrenadePath {
    /// Its position (x, y, z) after each sub-step, from the launch (index 0) on.
    pub xyz: Vec<f32>,
    pub n: usize,
    /// The bounces worth a sound and a squash, in pairs: sub-step index, impact speed.
    pub bounces: Vec<f64>,
    pub still: usize,
}

impl GrenadePath {
    pub fn new() -> GrenadePath {
        GrenadePath { xyz: vec![0.0; (GRENADE_FUSE_SUBSTEPS + 1) * 3], n: 0, bounces: Vec::new(), still: 0 }
    }
}

impl Default for GrenadePath {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a stink bomb launched with `g` will be, sub-step by sub-step, for `steps` sub-steps.
pub fn grenade_path(town: &Town, g: &GrenadeLike, out: &mut GrenadePath, steps: usize) {
    let mut s = *g;
    let n = steps.min(GRENADE_FUSE_SUBSTEPS);
    out.xyz[0] = s.x as f32;
    out.xyz[1] = s.y as f32;
    out.xyz[2] = s.z as f32;
    out.bounces.clear();
    out.still = n;
    for i in 1..=n {
        let hit = step_grenade(town, &mut s, GRENADE_SUBSTEP);
        out.xyz[i * 3] = s.x as f32;
        out.xyz[i * 3 + 1] = s.y as f32;
        out.xyz[i * 3 + 2] = s.z as f32;
        if hit > 1.5 {
            out.bounces.push(i as f64);
            out.bounces.push(hit);
        }
        if out.still == n && s.vy == 0.0 && s.vx * s.vx + s.vz * s.vz < 1e-4 {
            out.still = i;
        }
    }
    out.n = n + 1;
}

/// A townsperson's body in flight.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NpcBody {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
}

/// One step of a townsperson's flight. Returns true once they've come to rest.
pub fn step_npc_flight(town: &Town, n: &mut NpcBody, dt: f64) -> bool {
    let vy0 = n.vy;
    let prev_y = n.y;
    n.vy -= GRAVITY * dt;
    n.x += n.vx * dt;
    n.y += (vy0 + n.vy) * 0.5 * dt;
    n.z += n.vz * dt;
    let yq = prev_y.max(n.y);
    let mut fp = XZ { x: n.x, z: n.z };
    let mut fnn = XZ::default();
    if town.collide_body(&mut fp, n.y, yq, 0.35, 1.7, Some(&mut fnn), None) {
        n.x = fp.x;
        n.z = fp.z;
        let nl = {
            let h = fnn.x.hypot(fnn.z);
            if h == 0.0 { 1.0 } else { h }
        };
        let vn = (n.vx * fnn.x + n.vz * fnn.z) / nl;
        if vn < 0.0 {
            n.vx -= (1.5 * vn * fnn.x) / nl;
            n.vz -= (1.5 * vn * fnn.z) / nl;
        }
    }
    let floor = town.ground_height(n.x, n.z, yq);
    if n.y > floor {
        return false;
    }
    n.y = floor;
    if n.vy < -5.0 {
        n.vy = -n.vy * 0.35;
        n.vx *= 0.6;
        n.vz *= 0.6;
        return false;
    }
    n.vy = 0.0;
    n.vx = 0.0;
    n.vz = 0.0;
    true
}

/// Client-side dead reckoning for server-driven pedestrians.
pub fn step_npc_reckon(town: &Town, n: &mut NpcBody, dt: f64) {
    if n.y > 0.01 || n.vy != 0.0 {
        step_npc_flight(town, n, dt);
    } else {
        n.x += n.vx * dt;
        n.z += n.vz * dt;
    }
}
