//! The hand-drawn plan's data the simulation still needs (port of `layout.ts` + `districts.ts`):
//! edge flags, the district polygons and what picks a look for a spot. The street graph itself is
//! baked (see `town`).

use crate::sim::geom::{in_poly, p2, P2};

pub const EDGE_NO_CARS: u32 = 1;
pub const EDGE_NO_TRAFFIC: u32 = 2;
pub const EDGE_ALLEY: u32 = 4;
pub const EDGE_SPOKE: u32 = 8;
pub const EDGE_RING: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AreaKey {
    Maple,
    OldTown,
    Downtown,
    Plaza,
    Run,
    Mill,
}

/// A district: where it is and what gets built along its streets.
#[derive(Debug, Clone)]
pub struct District {
    pub area: AreaKey,
    pub poly: Vec<P2>,
    pub row: f64,
    pub stairs: f64,
    pub setback: f64,
}

fn bx(x0: f64, z0: f64, x1: f64, z1: f64) -> Vec<P2> {
    vec![p2(x0, z0), p2(x1, z0), p2(x1, z1), p2(x0, z1)]
}

const E: f64 = 117.5;

/// Maple Close's lane, from the ring road to the Crescent's apex.
pub fn maple_lane() -> Vec<P2> {
    vec![p2(-62.0, -108.0), p2(-70.0, -96.0), p2(-62.0, -80.0), p2(-56.0, -68.0), p2(-63.0, -57.0), p2(-65.0, -47.0)]
}

/// The Crescent's east half, from its apex down to Main Street.
pub fn crescent_east() -> Vec<P2> {
    [-75.0f64, -60.0, -45.0, -30.0, -15.0, 0.0]
        .iter()
        .map(|d| p2(-65.0 + 25.0 * (d * std::f64::consts::PI / 180.0).cos(), -22.0 + 25.0 * (d * std::f64::consts::PI / 180.0).sin()))
        .collect()
}

/// The districts (outline runs down the middle of the streets it ends at).
pub fn districts() -> Vec<District> {
    let lane = maple_lane();
    let cres = crescent_east();
    let mut maple = vec![p2(-E, -E), p2(-62.0, -E)];
    maple.extend(lane.iter().copied());
    maple.extend(cres.iter().copied());
    maple.push(p2(-E, -22.0));
    let mut old = vec![p2(-62.0, -E), p2(22.0, -E), p2(22.0, -22.0)];
    old.extend(cres.iter().rev().copied());
    old.extend(lane.iter().rev().copied());
    vec![
        District { area: AreaKey::Maple, poly: maple, row: 0.0, stairs: 0.0, setback: 2.5 },
        District { area: AreaKey::OldTown, poly: old, row: 0.5, stairs: 0.35, setback: 0.0 },
        District { area: AreaKey::Downtown, poly: bx(22.0, -E, E, -22.0), row: 0.0, stairs: 0.35, setback: 0.0 },
        District { area: AreaKey::Plaza, poly: bx(-E, -22.0, 22.0, 22.0), row: 0.55, stairs: 0.35, setback: 0.0 },
        District { area: AreaKey::Run, poly: bx(-E, 22.0, 22.0, E), row: 0.0, stairs: 0.3, setback: 0.0 },
        District { area: AreaKey::Mill, poly: bx(22.0, -22.0, E, E), row: 0.3, stairs: 0.35, setback: 0.0 },
    ]
}

/// The district at (x, z), or `None` out in the country past the town's edge.
pub fn area_at(ds: &[District], x: f64, z: f64) -> Option<AreaKey> {
    ds.iter().find(|d| in_poly(&d.poly, x, z)).map(|d| d.area)
}

/// A pick from `0..len` that's always the same for the same spot (the client and the server agree).
pub fn pick_at(len: usize, x: f64, z: f64, salt: i32) -> usize {
    let a = crate::sim::consts::js_round(x * 16.0) as i32;
    let b = crate::sim::consts::js_round(z * 16.0) as i32;
    let mut h: i32 = a.wrapping_mul(73856093) ^ b.wrapping_mul(19349663) ^ salt.wrapping_mul(83492791);
    h = (h ^ ((h as u32) >> 13) as i32).wrapping_mul(0x5bd1e995);
    h ^= ((h as u32) >> 15) as i32;
    (h as u32 as usize) % len
}

/// The plaza: paved, with the fountain in the middle.
pub const PLAZA: (f64, f64, f64, f64) = (-14.5, -14.5, 14.5, 14.5);
