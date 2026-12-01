//! Hitscan, shared by the server's verdict and the shooter's own prediction (port of `hitscan.ts`).

use crate::sim::consts::{GULL_R, WEAPONS};
use crate::sim::town::{ray_circle, ray_cylinder, ray_obb, ray_prism, Obb, Town};

/// Something a shot can hit: an upright cylinder (players, townsfolk) or, with `hw`/`hl`, a car's box.
#[derive(Debug, Clone, Copy, Default)]
pub struct ShotTarget {
    pub x: f64,
    pub z: f64,
    pub y0: f64,
    pub y1: f64,
    pub y: f64,
    pub r: f64,
    pub yaw: f64,
    /// `Some`: a car's box (half width, half length).
    pub hw: Option<f64>,
    pub hl: f64,
}

pub const RACCOON_TOP: f64 = 1.45;
pub const TOWNSFOLK_TOP: f64 = 1.7;

/// A gull at (x, y, z) as a shot finds it: a squat cylinder round its body.
pub fn gull_target(x: f64, y: f64, z: f64) -> ShotTarget {
    ShotTarget { x, z, y0: y - 0.25, y1: y + 0.4, y: y + 0.1, r: GULL_R + 0.15, ..Default::default() }
}

pub const GUN_Y: f64 = 1.0;
pub const DRIVE_GUN_Y: f64 = 1.1;
pub const EYE_Y: f64 = 1.75;
pub const DRIVE_EYE_Y: f64 = 2.3;

/// How high a shot from someone standing (or driving) at (x, y, z) leaves from.
pub fn shot_height(town: &Town, x: f64, y: f64, z: f64, driving: bool, eye: bool) -> f64 {
    let gun = y + if driving { DRIVE_GUN_Y } else { GUN_Y };
    if !eye {
        return gun;
    }
    let top = y + if driving { DRIVE_EYE_Y } else { EYE_Y };
    if town.segment_clear([x, gun, z], [x, top, z]) { top } else { gun }
}

/// Where one pellet went: its end (x, y, z) at distance `t`, and what it hit (indices, -1: nothing).
#[derive(Debug, Clone, Copy)]
pub struct Pellet {
    pub t: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub target: i32,
    pub bin: i32,
}

impl Default for Pellet {
    fn default() -> Self {
        Pellet { t: 0.0, x: 0.0, y: 0.0, z: 0.0, target: -1, bin: -1 }
    }
}

/// The weapon's definition (an out-of-range index reads as the fists).
pub fn weapon_def(weapon: i32) -> &'static crate::sim::consts::WeaponDef {
    usize::try_from(weapon).ok().and_then(|i| WEAPONS.get(i)).unwrap_or(&WEAPONS[0])
}

/// Aim angles on the wire, in 1/AIM_Q rad (int16).
pub const AIM_Q: f64 = 10000.0;

/// The yaw a shot aimed at `aim` flies along: a machine gun wobbles by the step.
pub fn shot_yaw(aim: f64, weapon: i32, tick: i64) -> f64 {
    let w = weapon_def(weapon);
    if w.pellets == 1 && w.spread != 0.0 { aim + (((tick % 3) - 1) as f64) * w.spread } else { aim }
}

pub const BLAST_CONE: f64 = 0.12;
pub const BLAST_FULL: f64 = 6.0;
pub const BLAST_FAR: f64 = 0.5;
pub const BLAST_KNOCKDOWN: i32 = 4;

/// Pellet `k`'s way (yaw, pitch) out of a shot along (yaw, pitch).
pub fn pellet_dir(yaw: f64, pitch: f64, weapon: i32, k: i32) -> (f64, f64) {
    let n = weapon_def(weapon).pellets;
    if n == 1 || k == 0 {
        return (yaw, pitch);
    }
    let (sy, cy, sp, cp) = (yaw.sin(), yaw.cos(), pitch.sin(), pitch.cos());
    let phi = (f64::from(k - 1) * 2.0 * std::f64::consts::PI) / f64::from(n - 1);
    let c = BLAST_CONE.cos();
    let a = phi.cos() * BLAST_CONE.sin();
    let b = phi.sin() * BLAST_CONE.sin();
    let dx = sy * cp * c + cy * a - sp * sy * b;
    let dy = sp * c + cp * b;
    let dz = cy * cp * c - sy * a - sp * cy * b;
    (dx.atan2(dz), dy.clamp(-1.0, 1.0).asin())
}

/// What a pellet of `weapon` that flew `t` m does.
pub fn pellet_damage(weapon: i32, t: f64) -> f64 {
    let w = weapon_def(weapon);
    if w.pellets == 1 || t <= BLAST_FULL {
        return w.damage;
    }
    w.damage * (1.0 - (1.0 - BLAST_FAR) * ((t - BLAST_FULL) / (w.range - BLAST_FULL)).min(1.0))
}

/// Fly one pellet from the muzzle (ox, oy, oz) along yaw `a`, pitched up by `pitch` (rad), at most `range` m.
#[allow(clippy::too_many_arguments)]
pub fn trace_pellet(town: &Town, ox: f64, oy: f64, oz: f64, a: f64, pitch: f64, range: f64, targets: &[ShotTarget], out: &mut Pellet) {
    let cp = pitch.cos();
    let d = [a.sin() * cp, pitch.sin(), a.cos() * cp];
    let o = [ox, oy, oz];
    let mut end_t = town.ray_static(o, d, range);
    out.target = -1;
    out.bin = -1;
    for (i, q) in targets.iter().enumerate() {
        let t = if let Some(hw) = q.hw {
            let obb = Obb { cx: q.x, cz: q.z, hx: hw, hz: q.hl, c: q.yaw.cos(), s: q.yaw.sin() };
            ray_prism(o, d, end_t, &obb, q.y0, q.y1)
        } else {
            ray_cylinder(o, d, end_t, q.x, q.z, q.r, q.y0, q.y1)
        };
        if t >= 0.0 && t < end_t {
            end_t = t;
            out.target = i as i32;
        }
    }
    let (bi, bt) = town.bin_on_ray(o, d, end_t);
    if bi >= 0 {
        out.bin = bi;
        out.target = -1;
        end_t = bt;
    }
    out.t = end_t;
    out.x = ox + d[0] * end_t;
    out.y = oy + d[1] * end_t;
    out.z = oz + d[2] * end_t;
}

/// The pitch that takes a shot along `yaw` onto the first target there the shooter can see, or `None`.
#[allow(clippy::too_many_arguments)]
pub fn auto_pitch(town: &Town, ox: f64, oy: f64, oz: f64, yaw: f64, range: f64, targets: &[ShotTarget]) -> Option<f64> {
    let dx = yaw.sin();
    let dz = yaw.cos();
    let mut best_t = f64::INFINITY;
    let mut pitch = None;
    for q in targets {
        let t = match q.hw {
            Some(hw) => ray_obb(ox, oz, dx, dz, q.x, q.z, q.yaw, hw, q.hl),
            None => ray_circle(ox, oz, dx, dz, q.x, q.z, q.r),
        };
        if t <= 1e-6 || t >= best_t || t.hypot(q.y - oy) > range {
            continue;
        }
        if !town.segment_clear([ox, oy, oz], [ox + dx * t, q.y, oz + dz * t]) {
            continue;
        }
        best_t = t;
        pitch = Some((q.y - oy).atan2(t));
    }
    pitch
}
