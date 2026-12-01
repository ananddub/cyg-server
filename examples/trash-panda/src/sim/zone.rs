//! The battle-royale fumes: a circle that closes in stages (port of `zone.ts`).

use crate::sim::consts::STEP_UP;
use crate::sim::rng::Mulberry32;
use crate::sim::town::Town;

pub const ZONE_R0: f64 = 185.0;
pub const ZONE_BOUND: f64 = 150.0;

#[derive(Debug, Clone, Copy)]
pub struct ZoneStage {
    pub hold: f64,
    pub close: f64,
    pub r: f64,
    pub dps: f64,
}

pub const ZONE_STAGES: [ZoneStage; 6] = [
    ZoneStage { hold: 40.0, close: 30.0, r: 115.0, dps: 1.0 },
    ZoneStage { hold: 25.0, close: 25.0, r: 70.0, dps: 2.0 },
    ZoneStage { hold: 20.0, close: 20.0, r: 40.0, dps: 4.0 },
    ZoneStage { hold: 20.0, close: 15.0, r: 20.0, dps: 7.0 },
    ZoneStage { hold: 15.0, close: 15.0, r: 8.0, dps: 10.0 },
    ZoneStage { hold: 30.0, close: 20.0, r: 0.0, dps: 15.0 },
];

pub const ZONE_FINAL_DPS: f64 = 15.0;

/// The synced part (the `Zone` state).
#[derive(Debug, Clone, Copy, Default)]
pub struct ZoneLike {
    pub x0: f64,
    pub z0: f64,
    pub r0: f64,
    pub x1: f64,
    pub z1: f64,
    pub r1: f64,
    pub shrink_at: f64,
    pub done_at: f64,
    pub stage: usize,
}

/// The fumes at one instant.
#[derive(Debug, Clone, Copy)]
pub struct ZoneState {
    pub x: f64,
    pub z: f64,
    pub r: f64,
    pub nx: f64,
    pub nz: f64,
    pub nr: f64,
    pub stage: usize,
    pub closing: bool,
    pub left: f64,
    pub dps: f64,
    pub final_: bool,
}

impl Default for ZoneState {
    fn default() -> Self {
        ZoneState { x: 0.0, z: 0.0, r: ZONE_R0, nx: 0.0, nz: 0.0, nr: ZONE_R0, stage: 0, closing: false, left: f64::INFINITY, dps: 0.0, final_: false }
    }
}

/// The fumes at room time `t` (frozen at `stop_at` once the round is decided, when non-zero).
pub fn zone_at(z: &ZoneLike, mut t: f64, stop_at: f64, out: &mut ZoneState) {
    if stop_at > 0.0 && t > stop_at {
        t = stop_at;
    }
    let final_ = z.stage >= ZONE_STAGES.len();
    out.stage = z.stage;
    out.final_ = final_;
    out.dps = if final_ { ZONE_FINAL_DPS } else { ZONE_STAGES[z.stage].dps };
    out.nx = z.x1;
    out.nz = z.z1;
    out.nr = z.r1;
    if final_ || t <= z.shrink_at {
        out.x = z.x0;
        out.z = z.z0;
        out.r = z.r0;
        out.closing = false;
        out.left = if final_ { f64::INFINITY } else { (z.shrink_at - t) / 1000.0 };
        return;
    }
    let f = ((t - z.shrink_at) / (z.done_at - z.shrink_at).max(1.0)).min(1.0);
    out.x = z.x0 + (z.x1 - z.x0) * f;
    out.z = z.z0 + (z.z1 - z.z0) * f;
    out.r = z.r0 + (z.r1 - z.r0) * f;
    out.closing = f < 1.0;
    out.left = ((z.done_at - t) / 1000.0).max(0.0);
}

/// How far outside the safe circle (x, z) is (negative: inside).
pub fn zone_depth(s: &ZoneState, x: f64, z: f64) -> f64 {
    (x - s.x).hypot(z - s.z) - s.r
}

/// Damage per second at `depth` metres into the fumes.
pub fn zone_damage(s: &ZoneState, depth: f64) -> f64 {
    if depth <= 0.0 { 0.0 } else { s.dps * (1.0 + (depth / 40.0).min(2.0)) }
}

fn inside_building(town: &Town, x: f64, z: f64) -> bool {
    let mut hit = false;
    town.for_boxes_in(x, z, x, z, |b| {
        if b.top > STEP_UP && x >= b.min_x && x <= b.max_x && z >= b.min_z && z <= b.max_z {
            hit = true;
        }
    });
    hit
}

/// The next circle (radius `r_next`) inside the current one.
pub fn next_circle(town: &Town, rand: &mut Mulberry32, cx: f64, cz: f64, r: f64, r_next: f64) -> (f64, f64) {
    let bound = (ZONE_BOUND - r_next).max(0.0);
    for _ in 0..24 {
        let a = std::f64::consts::PI * 2.0 * rand.next_f64();
        let d = rand.next_f64().sqrt() * (r - r_next).max(0.0);
        let x = cx + a.cos() * d;
        let z = cz + a.sin() * d;
        if x.abs() > bound || z.abs() > bound {
            continue;
        }
        if r_next < 25.0 && inside_building(town, x, z) {
            continue;
        }
        return (x, z);
    }
    (cx, cz)
}

/// A fresh per-round RNG for the circles (server side only).
pub fn zone_random(seed: u32) -> Mulberry32 {
    Mulberry32::new(seed ^ 0x5eed)
}
