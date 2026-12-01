//! The town and the queries over its static world (port of `town.ts` types + `map.ts`).
//!
//! The town is *baked*: `data/city.json` is the output of the original TypeScript generator
//! (`generateV2()`, no seed) written by `tools/gen-city`, so the Rust crate sees bit-identical
//! colliders without re-implementing the 900-line procedural generator. Everything the sim reads
//! (boxes, ramps, pits, bins, poles, roads, parking, loot cans) is loaded here; the traffic lanes
//! (`lanes`) and the sewer (`sewer`) are rebuilt in Rust from the street graph.

use std::cell::Cell;

use serde::Deserialize;
use smallvec::SmallVec;

use crate::sim::consts::{CAR_CLEAR, MAP_HALF, PLAYER_HEIGHT, STEP_UP};

/// The baked town.
pub const CITY_JSON: &str = include_str!("data/city.json");

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct XZ {
    pub x: f64,
    pub z: f64,
}

/// A turned rectangle: world → local is `lx = dx·c − dz·s, lz = dx·s + dz·c`.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
pub struct Obb {
    pub cx: f64,
    pub cz: f64,
    pub hx: f64,
    pub hz: f64,
    pub c: f64,
    pub s: f64,
}

/// A static collider: a column from the ground (or `base`) up to `top`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Box3 {
    pub min_x: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_z: f64,
    pub top: f64,
    pub base: Option<f64>,
    pub rot: Option<Obb>,
    pub pole: Option<u32>,
    pub loose: Option<u32>,
    /// `false`: not a ledge to climb (signs, parapets, posts, trees).
    pub grab: Option<bool>,
    pub tag: Option<u32>,
    pub holes: Option<Vec<Box3>>,
}

/// A walkable slope over a turned rectangle, rising along its local +Z from `h0` to `h1`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ramp {
    #[serde(flatten)]
    pub o: Obb,
    pub min_x: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_z: f64,
    pub h0: f64,
    pub h1: f64,
    pub solid: Option<bool>,
    pub thick: Option<f64>,
    pub stairs: Option<bool>,
    pub model: Option<bool>,
    pub tag: Option<u32>,
}

impl Ramp {
    #[inline]
    pub fn is_solid(&self) -> bool {
        self.solid == Some(true)
    }
}

/// A hole in the ground.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pit {
    #[serde(flatten)]
    pub o: Obb,
    pub min_x: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_z: f64,
    pub floor: f64,
}

/// A trash can a raccoon can hide in.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct BinSpot {
    pub x: f64,
    pub z: f64,
    pub y: f64,
    pub top: f64,
    pub rot: f64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct PoleSpot {
    pub x: f64,
    pub z: f64,
    pub prop: u32,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct ParkingSpot {
    pub x: f64,
    pub z: f64,
    pub yaw: f64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct PickupSpot {
    pub x: f64,
    pub y: Option<f64>,
    pub z: f64,
    pub kind: i32,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Crossing {
    pub x: f64,
    pub z: f64,
    pub s: f64,
    pub road_axis: Option<char>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct LooseSpot {
    pub x: f64,
    pub z: f64,
    pub prop: Option<u32>,
    pub bin: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bounds {
    pub min_x: f64,
    pub min_z: f64,
    pub max_x: f64,
    pub max_z: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoadNode {
    pub x: f64,
    pub z: f64,
    pub kind: Option<String>,
    pub r: f64,
    pub edges: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoadEdge {
    pub a: usize,
    pub b: usize,
    pub pts: Vec<crate::sim::geom::P2>,
    pub cum: Vec<f64>,
    pub len: f64,
    pub half: f64,
    pub walk: f64,
    pub flags: u32,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Roads {
    pub nodes: Vec<RoadNode>,
    pub edges: Vec<RoadEdge>,
}

/// The baked parts of the town the simulation reads.
#[derive(Debug, Clone, Deserialize)]
pub struct City {
    pub boxes: Vec<Box3>,
    pub ramps: Vec<Ramp>,
    pub pits: Vec<Pit>,
    pub bins: Vec<BinSpot>,
    pub poles: Vec<PoleSpot>,
    pub loose: Vec<LooseSpot>,
    pub parking: Vec<ParkingSpot>,
    pub pickups: Vec<PickupSpot>,
    pub crossings: Vec<Crossing>,
    /// The sidewalk graph pedestrians walk (and spawn points are picked from).
    #[serde(default)]
    pub nav: Vec<NavNode>,
    pub spawns: Vec<XZJson>,
    pub plaza: Bounds,
    pub roads: Roads,
}

/// One junction of the sidewalk graph.
#[derive(Debug, Clone, Deserialize)]
pub struct NavNode {
    pub x: f64,
    pub z: f64,
    pub links: Vec<usize>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct XZJson {
    pub x: f64,
    pub z: f64,
}

/// A trash can's radius (its collider is the square around it) and its height to the rim.
pub const BIN_R: f64 = 0.42;
pub const BIN_H: f64 = 1.0;
/// How close a shot has to pass to a can's middle to hit it.
pub const BIN_HIT_R: f64 = 0.6;

// ---------------------------------------------------------------- the static world
const CELL: f64 = 8.0;
const GRID_N: usize = ((MAP_HALF * 2.0) / CELL) as usize + 1 + 1; // ceil(330 / 8) + 1 = 43

#[inline]
fn cell_of(v: f64) -> usize {
    let c = ((v + MAP_HALF) / CELL).floor();
    c.max(0.0).min((GRID_N - 1) as f64) as usize
}

/// A city with its spatial hashes, sewer and lanes: everything a query needs.
#[derive(Debug)]
pub struct Town {
    pub city: City,
    box_grid: Vec<Vec<u32>>,
    ramp_grid: Vec<Vec<u32>>,
    pole_grid: Vec<Vec<u32>>,
    box_seen: Vec<Cell<u32>>,
    ramp_seen: Vec<Cell<u32>>,
    box_stamp: Cell<u32>,
    ramp_stamp: Cell<u32>,
    pub sewer: crate::sim::sewer::Sewer,
    pub lanes: Vec<crate::sim::lanes::Lane>,
}

// The `Cell`s are dedupe stamps for the spatial hash: a panic mid-query leaves them merely stale.
impl std::panic::RefUnwindSafe for Town {}

trait HasBounds {
    fn bounds(&self) -> (f64, f64, f64, f64);
}
impl HasBounds for Box3 {
    fn bounds(&self) -> (f64, f64, f64, f64) {
        (self.min_x, self.min_z, self.max_x, self.max_z)
    }
}
impl HasBounds for Ramp {
    fn bounds(&self) -> (f64, f64, f64, f64) {
        (self.min_x, self.min_z, self.max_x, self.max_z)
    }
}

fn hash_into<T: HasBounds>(items: &[T]) -> Vec<Vec<u32>> {
    let mut grid: Vec<Vec<u32>> = vec![Vec::new(); GRID_N * GRID_N];
    for (i, b) in items.iter().enumerate() {
        let (min_x, min_z, max_x, max_z) = b.bounds();
        for gx in cell_of(min_x)..=cell_of(max_x) {
            for gz in cell_of(min_z)..=cell_of(max_z) {
                grid[gx * GRID_N + gz].push(i as u32);
            }
        }
    }
    grid
}

/// Contacts: the walls a body touched in one `collide_body` call.
#[derive(Debug, Clone, Copy, Default)]
pub struct Contacts {
    pub n: usize,
    pub top: [f64; MAX_CONTACTS],
    pub nx: [f64; MAX_CONTACTS],
    pub nz: [f64; MAX_CONTACTS],
    pub grab: [bool; MAX_CONTACTS],
}
pub const MAX_CONTACTS: usize = 6;

impl Contacts {
    fn add(&mut self, top: f64, n: XZ, grab: bool) {
        if self.n >= MAX_CONTACTS {
            return;
        }
        let k = self.n;
        self.top[k] = top;
        self.nx[k] = n.x;
        self.nz[k] = n.z;
        self.grab[k] = grab;
        self.n += 1;
    }
}

#[inline]
fn to_local(o: &Obb, x: f64, z: f64) -> (f64, f64) {
    let dx = x - o.cx;
    let dz = z - o.cz;
    (dx * o.c - dz * o.s, dx * o.s + dz * o.c)
}

#[inline]
fn ramp_at(r: &Ramp, lz: f64) -> f64 {
    let t = (lz + r.o.hz) / (2.0 * r.o.hz);
    r.h0 + (r.h1 - r.h0) * t.clamp(0.0, 1.0)
}

/// Push circle `p` (radius `r`) out of axis-aligned box `b`; `n` gets the unit way out.
fn push_out_aabb(p: &mut XZ, b: &Box3, r: f64, n: &mut XZ) -> bool {
    let cx = b.min_x.max(p.x.min(b.max_x));
    let cz = b.min_z.max(p.z.min(b.max_z));
    let mut dx = p.x - cx;
    let mut dz = p.z - cz;
    let d2 = dx * dx + dz * dz;
    if d2 >= r * r {
        return false;
    }
    if d2 > 1e-9 {
        let d = d2.sqrt();
        dx /= d;
        dz /= d;
        p.x = cx + dx * r;
        p.z = cz + dz * r;
        n.x = dx;
        n.z = dz;
    } else {
        let l = p.x - b.min_x;
        let rr = b.max_x - p.x;
        let t = p.z - b.min_z;
        let bb = b.max_z - p.z;
        let m = l.min(rr).min(t).min(bb);
        if m == l {
            p.x = b.min_x - r;
            n.x = -1.0;
            n.z = 0.0;
        } else if m == rr {
            p.x = b.max_x + r;
            n.x = 1.0;
            n.z = 0.0;
        } else if m == t {
            p.z = b.min_z - r;
            n.x = 0.0;
            n.z = -1.0;
        } else {
            p.z = b.max_z + r;
            n.x = 0.0;
            n.z = 1.0;
        }
    }
    true
}

/// Push circle `p` out of turned rectangle `o`; `n` gets the unit way out (world).
pub fn push_out_obb(p: &mut XZ, o: &Obb, r: f64, n: &mut XZ) -> bool {
    let dx = p.x - o.cx;
    let dz = p.z - o.cz;
    let lx = dx * o.c - dz * o.s;
    let lz = dx * o.s + dz * o.c;
    let qx = if lx < -o.hx { -o.hx } else if lx > o.hx { o.hx } else { lx };
    let qz = if lz < -o.hz { -o.hz } else if lz > o.hz { o.hz } else { lz };
    let mut nx = lx - qx;
    let mut nz = lz - qz;
    let d2 = nx * nx + nz * nz;
    if d2 >= r * r {
        return false;
    }
    let (px, pz);
    if d2 > 1e-9 {
        let d = d2.sqrt();
        nx /= d;
        nz /= d;
        px = qx + nx * r;
        pz = qz + nz * r;
    } else {
        let ex = o.hx - lx.abs();
        let ez = o.hz - lz.abs();
        if ex <= ez {
            nx = if lx < 0.0 { -1.0 } else { 1.0 };
            nz = 0.0;
            px = nx * (o.hx + r);
            pz = lz;
        } else {
            nx = 0.0;
            nz = if lz < 0.0 { -1.0 } else { 1.0 };
            px = lx;
            pz = nz * (o.hz + r);
        }
    }
    p.x = o.cx + px * o.c + pz * o.s;
    p.z = o.cz - px * o.s + pz * o.c;
    n.x = nx * o.c + nz * o.s;
    n.z = -nx * o.s + nz * o.c;
    true
}

/// Keep a circle inside the map's square edge.
fn edge_clamp(p: &mut XZ, r: f64, mut out_n: Option<&mut XZ>) -> bool {
    let lim = MAP_HALF - r;
    let mut hit = false;
    if p.x < -lim {
        p.x = -lim;
        hit = true;
        if let Some(n) = out_n.as_deref_mut() {
            n.x += 1.0;
        }
    }
    if p.x > lim {
        p.x = lim;
        hit = true;
        if let Some(n) = out_n.as_deref_mut() {
            n.x -= 1.0;
        }
    }
    if p.z < -lim {
        p.z = -lim;
        hit = true;
        if let Some(n) = out_n.as_deref_mut() {
            n.z += 1.0;
        }
    }
    if p.z > lim {
        p.z = lim;
        hit = true;
        if let Some(n) = out_n.as_deref_mut() {
            n.z -= 1.0;
        }
    }
    hit
}

/// A thing a car-or-body test treats as `pointInBox`.
pub fn point_in_box(b: &Box3, x: f64, z: f64) -> bool {
    match &b.rot {
        None => x >= b.min_x && x <= b.max_x && z >= b.min_z && z <= b.max_z,
        Some(o) => {
            let (lx, lz) = to_local(o, x, z);
            lx.abs() <= o.hx && lz.abs() <= o.hz
        }
    }
}

pub fn in_ramp(r: &Ramp, x: f64, z: f64) -> bool {
    let (lx, lz) = to_local(&r.o, x, z);
    lx.abs() <= r.o.hx && lz.abs() <= r.o.hz
}

pub fn ramp_height(r: &Ramp, x: f64, z: f64) -> f64 {
    ramp_at(r, to_local(&r.o, x, z).1)
}

/// Posts, trunks, hydrants and trash cans: too thin to stop a bullet (or hide a raccoon).
pub fn thin(b: &Box3) -> bool {
    match &b.rot {
        Some(o) => o.hx < 0.5 && o.hz < 0.5,
        None => b.max_x - b.min_x < 1.0 && b.max_z - b.min_z < 1.0,
    }
}

impl Town {
    /// The baked town (`data/city.json`).
    pub fn load() -> Town {
        let city: City = serde_json::from_str(CITY_JSON).expect("baked city.json");
        Town::from_city(city)
    }

    /// A town (or a test's synthetic geometry) from its parts.
    pub fn from_city(city: City) -> Town {
        let box_grid = hash_into(&city.boxes);
        let ramp_grid = hash_into(&city.ramps);
        let pole_grid = box_grid
            .iter()
            .map(|cell| cell.iter().copied().filter(|&i| city.boxes[i as usize].pole.is_some()).collect())
            .collect();
        let mut t = Town {
            box_seen: (0..city.boxes.len()).map(|_| Cell::new(0)).collect(),
            ramp_seen: (0..city.ramps.len()).map(|_| Cell::new(0)).collect(),
            box_grid,
            ramp_grid,
            pole_grid,
            box_stamp: Cell::new(0),
            ramp_stamp: Cell::new(0),
            sewer: crate::sim::sewer::Sewer::default(),
            lanes: Vec::new(),
            city,
        };
        t.sewer = crate::sim::sewer::build_sewer(&t);
        t.lanes = crate::sim::lanes::build_lanes(&t.city.roads);
        t
    }

    /// A synthetic town of just these colliders (no roads, no sewer).
    pub fn synthetic(boxes: Vec<Box3>, ramps: Vec<Ramp>, pits: Vec<Pit>) -> Town {
        Town::from_city(City {
            boxes,
            ramps,
            pits,
            bins: vec![],
            poles: vec![],
            loose: vec![],
            parking: vec![],
            nav: vec![],
            pickups: vec![],
            crossings: vec![],
            spawns: vec![],
            plaza: Bounds::default(),
            roads: Roads { nodes: vec![], edges: vec![] },
        })
    }

    /// The trash can whose centre is nearest (x, z) within `reach` (and whose floor is near `y`), or -1.
    pub fn nearest_bin(&self, x: f64, y: f64, z: f64, reach: f64) -> i32 {
        let mut best = -1;
        let mut best_d = reach * reach;
        for (i, b) in self.city.bins.iter().enumerate() {
            let d = (b.x - x).powi(2) + (b.z - z).powi(2);
            if d <= best_d && (b.y - y).abs() < 0.6 {
                best_d = d;
                best = i as i32;
            }
        }
        best
    }

    fn boxes_in(&self, grid: &[Vec<u32>], min_x: f64, min_z: f64, max_x: f64, max_z: f64, mut f: impl FnMut(&Box3)) {
        let mut stamp = self.box_stamp.get().wrapping_add(1);
        if stamp == 0 {
            for c in &self.box_seen {
                c.set(0);
            }
            stamp = 1;
        }
        self.box_stamp.set(stamp);
        for gx in cell_of(min_x)..=cell_of(max_x) {
            for gz in cell_of(min_z)..=cell_of(max_z) {
                for &i in &grid[gx * GRID_N + gz] {
                    let seen = &self.box_seen[i as usize];
                    if seen.get() == stamp {
                        continue;
                    }
                    seen.set(stamp);
                    let b = &self.city.boxes[i as usize];
                    if b.max_x < min_x || b.min_x > max_x || b.max_z < min_z || b.min_z > max_z {
                        continue;
                    }
                    f(b);
                }
            }
        }
    }

    /// Calls `f` once for every box whose bounds overlap the rectangle.
    pub fn for_boxes_in(&self, min_x: f64, min_z: f64, max_x: f64, max_z: f64, f: impl FnMut(&Box3)) {
        self.boxes_in(&self.box_grid, min_x, min_z, max_x, max_z, f);
    }

    /// Calls `f` once for every ramp whose bounds overlap the rectangle.
    pub fn for_ramps_in(&self, min_x: f64, min_z: f64, max_x: f64, max_z: f64, mut f: impl FnMut(&Ramp)) {
        if self.city.ramps.is_empty() {
            return;
        }
        let mut stamp = self.ramp_stamp.get().wrapping_add(1);
        if stamp == 0 {
            for c in &self.ramp_seen {
                c.set(0);
            }
            stamp = 1;
        }
        self.ramp_stamp.set(stamp);
        for gx in cell_of(min_x)..=cell_of(max_x) {
            for gz in cell_of(min_z)..=cell_of(max_z) {
                for &i in &self.ramp_grid[gx * GRID_N + gz] {
                    let seen = &self.ramp_seen[i as usize];
                    if seen.get() == stamp {
                        continue;
                    }
                    seen.set(stamp);
                    let r = &self.city.ramps[i as usize];
                    if r.max_x < min_x || r.min_x > max_x || r.max_z < min_z || r.min_z > max_z {
                        continue;
                    }
                    f(r);
                }
            }
        }
    }

    /// Push a body (a circle of radius `r`, feet at `y`, `h` tall) out of the static world.
    /// Returns whether anything pushed; `out_n` gets the summed push normal, `contacts` the walls.
    pub fn collide_body(
        &self,
        p: &mut XZ,
        y: f64,
        y0: f64,
        r: f64,
        h: f64,
        mut out_n: Option<&mut XZ>,
        mut contacts: Option<&mut Contacts>,
    ) -> bool {
        let mut hit = false;
        let mut nx = 0.0;
        let mut nz = 0.0;
        if let Some(c) = contacts.as_deref_mut() {
            c.n = 0;
        }
        let mut cn = XZ::default();
        let (px, pz) = (p.x, p.z);
        self.for_boxes_in(px - r, pz - r, px + r, pz + r, |b| {
            if b.top <= y0 + STEP_UP {
                return;
            }
            if let Some(base) = b.base {
                if base >= y + h || point_in_box(b, p.x, p.z) {
                    return;
                }
            }
            let pushed = match &b.rot {
                Some(o) => push_out_obb(p, o, r, &mut cn),
                None => push_out_aabb(p, b, r, &mut cn),
            };
            if !pushed {
                return;
            }
            hit = true;
            nx += cn.x;
            nz += cn.z;
            if let Some(c) = contacts.as_deref_mut() {
                c.add(b.top, cn, b.grab != Some(false) && b.pole.is_none());
            }
        });
        let (px, pz) = (p.x, p.z); // (the ramps look around where the boxes left us)
        self.for_ramps_in(px - r, pz - r, px + r, pz + r, |q| {
            if !q.is_solid() {
                return;
            }
            let (lx, lz) = to_local(&q.o, p.x, p.z);
            let inside = lx.abs() <= q.o.hx && lz.abs() <= q.o.hz;
            let hc = ramp_at(q, lz);
            if hc <= y0 + STEP_UP {
                return;
            }
            if let Some(th) = q.thick {
                if hc - th >= y + h || inside {
                    return;
                }
            }
            if !push_out_obb(p, &q.o, r, &mut cn) {
                return;
            }
            hit = true;
            nx += cn.x;
            nz += cn.z;
            if let Some(c) = contacts.as_deref_mut() {
                c.add(hc, cn, true);
            }
        });
        if y0 < -STEP_UP {
            for q in &self.city.pits {
                let (lx, lz) = to_local(&q.o, p.x, p.z);
                if lx.abs() > q.o.hx || lz.abs() > q.o.hz {
                    continue;
                }
                let mx = q.o.hx - r;
                let mz = q.o.hz - r;
                let (mut qx, mut qz, mut ix, mut iz) = (lx, lz, 0.0f64, 0.0f64);
                if qx > mx {
                    qx = mx;
                    ix = -1.0;
                } else if qx < -mx {
                    qx = -mx;
                    ix = 1.0;
                }
                if qz > mz {
                    qz = mz;
                    iz = -1.0;
                } else if qz < -mz {
                    qz = -mz;
                    iz = 1.0;
                }
                if ix == 0.0 && iz == 0.0 {
                    continue;
                }
                p.x = q.o.cx + qx * q.o.c + qz * q.o.s;
                p.z = q.o.cz - qx * q.o.s + qz * q.o.c;
                let il = (ix * ix + iz * iz).sqrt();
                cn.x = (ix * q.o.c + iz * q.o.s) / il;
                cn.z = (-ix * q.o.s + iz * q.o.c) / il;
                hit = true;
                nx += cn.x;
                nz += cn.z;
                if let Some(c) = contacts.as_deref_mut() {
                    c.add(0.0, cn, true);
                }
            }
        }
        if let Some(o) = out_n.as_deref_mut() {
            o.x = nx;
            o.z = nz;
        }
        edge_clamp(p, r, out_n) || hit
    }

    /// Push a car's circle out of the static world.
    pub fn collide_car(&self, p: &mut XZ, r: f64, mut out_n: Option<&mut XZ>) -> bool {
        let mut hit = false;
        let mut nx = 0.0;
        let mut nz = 0.0;
        let mut cn = XZ::default();
        let (px, pz) = (p.x, p.z);
        self.for_boxes_in(px - r, pz - r, px + r, pz + r, |b| {
            if b.top < 0.3 || b.pole.is_some() || b.loose.is_some() || b.base.is_some_and(|v| v > CAR_CLEAR) {
                return;
            }
            let pushed = match &b.rot {
                Some(o) => push_out_obb(p, o, r, &mut cn),
                None => push_out_aabb(p, b, r, &mut cn),
            };
            if !pushed {
                return;
            }
            hit = true;
            nx += cn.x;
            nz += cn.z;
        });
        let (px, pz) = (p.x, p.z); // (the ramps look around where the boxes left us)
        self.for_ramps_in(px - r, pz - r, px + r, pz + r, |q| {
            if !q.is_solid() || q.thick.is_some_and(|th| q.h0.min(q.h1) - th > CAR_CLEAR) {
                return;
            }
            if !push_out_obb(p, &q.o, r, &mut cn) {
                return;
            }
            hit = true;
            nx += cn.x;
            nz += cn.z;
        });
        for q in &self.city.pits {
            if p.x + r < q.min_x || p.x - r > q.max_x || p.z + r < q.min_z || p.z - r > q.max_z {
                continue;
            }
            if !push_out_obb(p, &q.o, r, &mut cn) {
                continue;
            }
            hit = true;
            nx += cn.x;
            nz += cn.z;
        }
        if let Some(o) = out_n.as_deref_mut() {
            o.x = nx;
            o.z = nz;
        }
        edge_clamp(p, r, out_n) || hit
    }

    pub fn collide_circle(&self, p: &mut XZ, y: f64, r: f64, for_car: bool, out_n: Option<&mut XZ>) -> bool {
        if for_car {
            self.collide_car(p, r, out_n)
        } else {
            self.collide_body(p, y, y, r, PLAYER_HEIGHT, out_n, None)
        }
    }

    /// Every lamp post within `r` of (x, z), standing or not (indices into `city.poles`), appended to `out`.
    pub fn poles_near(&self, x: f64, z: f64, r: f64, out: &mut impl Extend<u32>) {
        self.boxes_in(&self.pole_grid, x - r, z - r, x + r, z + r, |b| {
            let Some(pi) = b.pole else { return };
            let q = &self.city.poles[pi as usize];
            if (q.x - x).powi(2) + (q.z - z).powi(2) <= r * r {
                out.extend(std::iter::once(pi));
            }
        });
    }

    /// The floor of the pit (x, z) is in, or 0 (the ground).
    pub fn pit_floor(&self, x: f64, z: f64) -> f64 {
        let mut h = 0.0;
        for q in &self.city.pits {
            if x < q.min_x || x > q.max_x || z < q.min_z || z > q.max_z {
                continue;
            }
            let (lx, lz) = to_local(&q.o, x, z);
            if lx.abs() <= q.o.hx && lz.abs() <= q.o.hz && q.floor < h {
                h = q.floor;
            }
        }
        h
    }

    /// Highest static floor under (x, z) that a body at height `y` can stand on.
    pub fn ground_height(&self, x: f64, z: f64, y: f64) -> f64 {
        let mut h = self.pit_floor(x, z);
        let lim = y + STEP_UP;
        self.for_boxes_in(x, z, x, z, |b| {
            if b.top <= lim && b.top > h && point_in_box(b, x, z) {
                h = b.top;
            }
        });
        self.for_ramps_in(x, z, x, z, |r| {
            let (lx, lz) = to_local(&r.o, x, z);
            if lx.abs() > r.o.hx || lz.abs() > r.o.hz {
                return;
            }
            let rh = ramp_at(r, lz);
            if rh <= lim && rh > h {
                h = rh;
            }
        });
        h
    }

    /// The lowest underside of a floating slab over (x, z) at or above height `y` (infinity: open sky).
    pub fn ceiling_above(&self, x: f64, z: f64, y: f64) -> f64 {
        let mut c = f64::INFINITY;
        self.for_boxes_in(x, z, x, z, |b| {
            if let Some(base) = b.base {
                if base >= y && base < c && point_in_box(b, x, z) {
                    c = base;
                }
            }
        });
        self.for_ramps_in(x, z, x, z, |r| {
            let Some(th) = r.thick else { return };
            let (lx, lz) = to_local(&r.o, x, z);
            if lx.abs() > r.o.hx || lz.abs() > r.o.hz {
                return;
            }
            let under = ramp_at(r, lz) - th;
            if under >= y && under < c {
                c = under;
            }
        });
        c
    }

    /// True when a car may not drive over (x, z).
    pub fn on_ramp(&self, x: f64, z: f64) -> bool {
        let mut on = false;
        self.for_ramps_in(x, z, x, z, |r| {
            if on {
                return;
            }
            let (lx, lz) = to_local(&r.o, x, z);
            if lx.abs() > r.o.hx || lz.abs() > r.o.hz {
                return;
            }
            if r.thick.is_some_and(|th| ramp_at(r, lz) - th > CAR_CLEAR) {
                return;
            }
            on = true;
        });
        on
    }

    /// Is (x, z) inside something solid that stands on the ground?
    pub fn inside_solid(&self, x: f64, z: f64) -> bool {
        let mut inside = false;
        self.for_boxes_in(x, z, x, z, |b| {
            if !inside && b.top > STEP_UP && b.base.is_none() && point_in_box(b, x, z) {
                inside = true;
            }
        });
        inside
    }

    /// Is the point (x, y, z) inside something: a box, under a ramp's surface, or under the ground?
    pub fn solid_at(&self, x: f64, y: f64, z: f64) -> bool {
        if y < self.pit_floor(x, z) {
            return true;
        }
        let mut solid = false;
        self.for_boxes_in(x, z, x, z, |b| {
            if !solid && y < b.top && y > b.base.unwrap_or(f64::NEG_INFINITY) && point_in_box(b, x, z) {
                solid = true;
            }
        });
        if solid {
            return true;
        }
        self.for_ramps_in(x, z, x, z, |r| {
            if solid {
                return;
            }
            let (lx, lz) = to_local(&r.o, x, z);
            if lx.abs() > r.o.hx || lz.abs() > r.o.hz {
                return;
            }
            let h = ramp_at(r, lz);
            if y < h && r.thick.is_none_or(|th| y > h - th) {
                solid = true;
            }
        });
        solid
    }

    /// 2D ray against static colliders taller than `min_top`; the distance to the first hit, or `max_t`.
    pub fn raycast_static(&self, ox: f64, oz: f64, dx: f64, dz: f64, max_t: f64, min_top: f64, at_y: f64) -> f64 {
        let mut best = max_t;
        let ex = ox + dx * max_t;
        let ez = oz + dz * max_t;
        let (min_x, min_z, max_x, max_z) = (ox.min(ex), oz.min(ez), ox.max(ex), oz.max(ez));
        self.for_boxes_in(min_x, min_z, max_x, max_z, |b| {
            if b.top < min_top || b.base.is_some_and(|v| v > at_y) || thin(b) {
                return;
            }
            let t = match &b.rot {
                Some(o) => ray_obb_cs(ox, oz, dx, dz, o),
                None => ray_slab(ox, oz, dx, dz, b.min_x, b.min_z, b.max_x, b.max_z),
            };
            if t >= 0.0 && t < best {
                best = t;
            }
        });
        self.for_ramps_in(min_x, min_z, max_x, max_z, |r| {
            if !r.is_solid() || r.h0.max(r.h1) < min_top {
                return;
            }
            if r.thick.is_some_and(|th| r.h0.min(r.h1) - th > at_y) {
                return;
            }
            let t = ray_obb_cs(ox, oz, dx, dz, &r.o);
            if t >= 0.0 && t < best {
                best = t;
            }
        });
        best
    }

    /// Does the straight line a→b pass through solid ramp `r`?
    pub fn segment_hits_ramp(&self, r: &Ramp, a: [f64; 3], b: [f64; 3]) -> bool {
        let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
        if !r.is_solid() {
            return false;
        }
        let Some((t0, t1)) = clip_seg(&r.o, a[0], a[2], dx, dz) else { return false };
        for k in 0..3 {
            let t = t0 + (t1 - t0) * f64::from(k) / 2.0;
            let sh = ramp_height(r, a[0] + dx * t, a[2] + dz * t);
            let y = a[1] + (b[1] - a[1]) * t;
            if y < sh && r.thick.is_none_or(|th| y > sh - th) {
                return true;
            }
        }
        false
    }

    /// Is the straight line a→b clear of the static world? (`past`: parts to ignore, by box index is unsupported here.)
    pub fn segment_clear(&self, a: [f64; 3], b: [f64; 3]) -> bool {
        let (ax, ay, az) = (a[0], a[1], a[2]);
        let (bx, by, bz) = (b[0], b[1], b[2]);
        let (dx, dy, dz) = (bx - ax, by - ay, bz - az);
        let mut clear = true;
        let (min_x, min_z, max_x, max_z) = (ax.min(bx), az.min(bz), ax.max(bx), az.max(bz));
        self.for_boxes_in(min_x, min_z, max_x, max_z, |bx_| {
            if clear && !thin(bx_) && segment_hits_box(bx_, a, b) {
                clear = false;
            }
        });
        if !clear {
            return false;
        }
        self.for_ramps_in(min_x, min_z, max_x, max_z, |r| {
            if clear && self.segment_hits_ramp(r, a, b) {
                clear = false;
            }
        });
        if !clear {
            return false;
        }
        if ay < 0.0 || by < 0.0 {
            for q in &self.city.pits {
                let Some((t0, t1)) = clip_seg(&q.o, ax, az, dx, dz) else { continue };
                if t0 > 0.0 && ay + dy * t0 < 0.0 {
                    return false;
                }
                if t1 < 1.0 && ay + dy * t1 < 0.0 {
                    return false;
                }
            }
        }
        true
    }

    fn seg_enter_ground(&self, o: [f64; 3], s: [f64; 3]) -> f64 {
        let mut best = 2.0;
        let mut spans: SmallVec<[(f64, f64); 4]> = SmallVec::new();
        for q in &self.city.pits {
            let Some((p0, p1)) = clip_seg(&q.o, o[0], o[2], s[0], s[2]) else { continue };
            spans.push((p0, p1));
            if let Some((i0, _)) = lin_between(o[1] + s[1] * p0, o[1] + s[1] * p1, f64::NEG_INFINITY, q.floor) {
                best = f64::min(best, p0 + (p1 - p0) * i0);
            }
        }
        if let Some((i0, i1)) = lin_between(o[1], o[1] + s[1], f64::NEG_INFINITY, 0.0) {
            let mut u = i0;
            let end = i1;
            let mut moved = true;
            while moved && u <= end {
                moved = false;
                for &(a, b) in &spans {
                    if a <= u + 1e-9 && b > u + 1e-9 {
                        u = b;
                        moved = true;
                    }
                }
            }
            if u <= end {
                best = best.min(u);
            }
        }
        if best <= 1.0 { best } else { -1.0 }
    }

    /// The ray from `o` along the unit `d` against the static world; the distance to where it first
    /// goes in (0: it starts inside), or `max_t` when nothing stops it.
    pub fn ray_static(&self, o: [f64; 3], d: [f64; 3], max_t: f64) -> f64 {
        let s = [d[0] * max_t, d[1] * max_t, d[2] * max_t];
        let g = self.seg_enter_ground(o, s);
        let mut best = if g >= 0.0 { g } else { 1.0 };
        let n = ((max_t / RAY_STRETCH).ceil() as i64).max(1);
        let mut k = 0;
        while k < n && (k as f64) / (n as f64) < best {
            let u0 = k as f64 / n as f64;
            let u1 = best.min((k + 1) as f64 / n as f64);
            let (x0, z0) = (o[0] + s[0] * u0, o[2] + s[2] * u0);
            let (x1, z1) = (o[0] + s[0] * u1, o[2] + s[2] * u1);
            let (min_x, min_z, max_x, max_z) = (x0.min(x1), z0.min(z1), x0.max(x1), z0.max(z1));
            self.for_boxes_in(min_x, min_z, max_x, max_z, |b| {
                if thin(b) {
                    return;
                }
                let u = seg_enter_box(b, o, s);
                if u >= 0.0 && u < best {
                    best = u;
                }
            });
            self.for_ramps_in(min_x, min_z, max_x, max_z, |r| {
                let u = seg_enter_ramp(r, o, s);
                if u >= 0.0 && u < best {
                    best = u;
                }
            });
            k += 1;
        }
        best * max_t
    }

    /// The first trash can the ray hits before `max_t`: (index or -1, distance).
    pub fn bin_on_ray(&self, o: [f64; 3], d: [f64; 3], max_t: f64) -> (i32, f64) {
        let mut out = (-1, max_t);
        for (i, b) in self.city.bins.iter().enumerate() {
            if (o[0] - b.x).powi(2) + (o[2] - b.z).powi(2) < BIN_HIT_R * BIN_HIT_R {
                continue;
            }
            let t = ray_cylinder(o, d, out.1, b.x, b.z, BIN_HIT_R, b.y, b.top + 0.2);
            if t >= 0.0 && t < out.1 {
                out = (i as i32, t);
            }
        }
        out
    }

    /// Is there room for something of radius `r` standing at (x, y, z)? (`roomAt`)
    pub fn room_at(&self, x: f64, z: f64, y: f64, r: f64) -> bool {
        room_among(&self.city.boxes, &self.city.ramps, &self.city.pits, x, z, y, r)
    }
}

impl City {
    /// Is (x, z) at least `r` m from every loot can (a spawn point)? (`clearOfLoot`)
    pub fn clear_of_loot(&self, x: f64, z: f64, r: f64) -> bool {
        self.pickups.iter().all(|p| (p.x - x).powi(2) + (p.z - z).powi(2) >= r * r)
    }
}

/// A long ray is looked at in stretches this long (m).
const RAY_STRETCH: f64 = 12.0;

/// `roomAmong`.
pub fn room_among(boxes: &[Box3], ramps: &[Ramp], pits: &[Pit], x: f64, z: f64, y: f64, r: f64) -> bool {
    for b in boxes {
        if b.top <= y + 0.05 || b.base.is_some_and(|v| v > y + 1.3) {
            continue;
        }
        if x + r < b.min_x || x - r > b.max_x || z + r < b.min_z || z - r > b.max_z {
            continue;
        }
        let Some(o) = &b.rot else { return false };
        let dx = x - o.cx;
        let dz = z - o.cz;
        let lx = dx * o.c - dz * o.s;
        let lz = dx * o.s + dz * o.c;
        if (lx.abs() - o.hx).max(0.0).powi(2) + (lz.abs() - o.hz).max(0.0).powi(2) < r * r {
            return false;
        }
    }
    for q in ramps {
        if !q.is_solid() || x + r < q.min_x || x - r > q.max_x || z + r < q.min_z || z - r > q.max_z {
            continue;
        }
        let dx = x - q.o.cx;
        let dz = z - q.o.cz;
        let lx = dx * q.o.c - dz * q.o.s;
        let lz = dx * q.o.s + dz * q.o.c;
        if (lx.abs() - q.o.hx).max(0.0).powi(2) + (lz.abs() - q.o.hz).max(0.0).powi(2) < r * r {
            return false;
        }
    }
    for q in pits {
        if y >= 0.0 && x + r > q.min_x && x - r < q.max_x && z + r > q.min_z && z - r < q.max_z {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------- rays
fn ray_obb_cs(ox: f64, oz: f64, dx: f64, dz: f64, o: &Obb) -> f64 {
    let px = ox - o.cx;
    let pz = oz - o.cz;
    let lox = px * o.c - pz * o.s;
    let loz = px * o.s + pz * o.c;
    let ldx = dx * o.c - dz * o.s;
    let ldz = dx * o.s + dz * o.c;
    ray_slab(lox, loz, ldx, ldz, -o.hx, -o.hz, o.hx, o.hz)
}

/// Clip the segment from (ox, oz) along (dx, dz), t in [0, 1], to a rectangle in its own frame.
pub fn clip_seg(o: &Obb, ox: f64, oz: f64, dx: f64, dz: f64) -> Option<(f64, f64)> {
    let px = ox - o.cx;
    let pz = oz - o.cz;
    let lox = px * o.c - pz * o.s;
    let loz = px * o.s + pz * o.c;
    let ldx = dx * o.c - dz * o.s;
    let ldz = dx * o.s + dz * o.c;
    clip_slab(lox, loz, ldx, ldz, -o.hx, -o.hz, o.hx, o.hz)
}

fn clip_slab(ox: f64, oz: f64, dx: f64, dz: f64, min_x: f64, min_z: f64, max_x: f64, max_z: f64) -> Option<(f64, f64)> {
    let mut t0 = 0.0;
    let mut t1 = 1.0;
    if dx.abs() < 1e-12 {
        if ox < min_x || ox > max_x {
            return None;
        }
    } else {
        let mut a = (min_x - ox) / dx;
        let mut b = (max_x - ox) / dx;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        if a > t0 {
            t0 = a;
        }
        if b < t1 {
            t1 = b;
        }
    }
    if dz.abs() < 1e-12 {
        if oz < min_z || oz > max_z {
            return None;
        }
    } else {
        let mut a = (min_z - oz) / dz;
        let mut b = (max_z - oz) / dz;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        if a > t0 {
            t0 = a;
        }
        if b < t1 {
            t1 = b;
        }
    }
    if t0 > t1 { None } else { Some((t0, t1)) }
}

/// Does the straight line a→b pass through box `b` (a column from `base`, or the ground, up to `top`)?
pub fn segment_hits_box(b: &Box3, a: [f64; 3], e: [f64; 3]) -> bool {
    if b.holes.is_some() {
        return seg_enter_box(b, a, [e[0] - a[0], e[1] - a[1], e[2] - a[2]]) >= 0.0;
    }
    let (dx, dz) = (e[0] - a[0], e[2] - a[2]);
    let clip = match &b.rot {
        Some(o) => clip_seg(o, a[0], a[2], dx, dz),
        None => clip_slab(a[0], a[2], dx, dz, b.min_x, b.min_z, b.max_x, b.max_z),
    };
    let Some((t0, t1)) = clip else { return false };
    let y0 = a[1] + (e[1] - a[1]) * t0;
    let y1 = a[1] + (e[1] - a[1]) * t1;
    y0.min(y1) < b.top && y0.max(y1) > b.base.unwrap_or(f64::NEG_INFINITY)
}

/// Where on [0, 1] a straight `g` (g0 at 0, g1 at 1) is between `lo` and `hi`.
fn lin_between(g0: f64, g1: f64, lo: f64, hi: f64) -> Option<(f64, f64)> {
    let dg = g1 - g0;
    if dg.abs() < 1e-12 {
        if !(g0 > lo && g0 < hi) {
            return None;
        }
        return Some((0.0, 1.0));
    }
    let mut a = (lo - g0) / dg;
    let mut b = (hi - g0) / dg;
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    let t0 = a.max(0.0);
    let t1 = b.min(1.0);
    if t0 <= t1 { Some((t0, t1)) } else { None }
}

fn seg_in_box(b: &Box3, o: [f64; 3], s: [f64; 3]) -> Option<(f64, f64)> {
    let clip = match &b.rot {
        Some(r) => clip_seg(r, o[0], o[2], s[0], s[2]),
        None => clip_slab(o[0], o[2], s[0], s[2], b.min_x, b.min_z, b.max_x, b.max_z),
    };
    let (t0, t1) = clip?;
    let (i0, i1) = lin_between(o[1] + s[1] * t0, o[1] + s[1] * t1, b.base.unwrap_or(f64::NEG_INFINITY), b.top)?;
    Some((t0 + (t1 - t0) * i0, t0 + (t1 - t0) * i1))
}

fn seg_enter_box(b: &Box3, o: [f64; 3], s: [f64; 3]) -> f64 {
    let Some((t0, end)) = seg_in_box(b, o, s) else { return -1.0 };
    let mut u = t0;
    let Some(holes) = &b.holes else { return u };
    let mut spans: SmallVec<[(f64, f64); 12]> = SmallVec::new();
    for h in holes {
        if let Some(sp) = seg_in_box(h, o, s) {
            spans.push(sp);
        }
    }
    let mut moved = true;
    while moved && u <= end {
        moved = false;
        for &(a, bb) in &spans {
            if a <= u + 1e-9 && bb > u + 1e-9 {
                u = bb;
                moved = true;
            }
        }
    }
    if u <= end { u } else { -1.0 }
}

fn seg_enter_ramp(r: &Ramp, o: [f64; 3], s: [f64; 3]) -> f64 {
    if !r.is_solid() {
        return -1.0;
    }
    let Some((t0, t1)) = clip_seg(&r.o, o[0], o[2], s[0], s[2]) else { return -1.0 };
    let g0 = o[1] + s[1] * t0 - ramp_height(r, o[0] + s[0] * t0, o[2] + s[2] * t0);
    let g1 = o[1] + s[1] * t1 - ramp_height(r, o[0] + s[0] * t1, o[2] + s[2] * t1);
    match lin_between(g0, g1, r.thick.map_or(f64::NEG_INFINITY, |t| -t), 0.0) {
        Some((i0, _)) => t0 + (t1 - t0) * i0,
        None => -1.0,
    }
}

/// The ray against an upright cylinder: the distance to where it goes in (0: inside), or -1.
#[allow(clippy::too_many_arguments)]
pub fn ray_cylinder(o: [f64; 3], d: [f64; 3], max_t: f64, cx: f64, cz: f64, r: f64, y0: f64, y1: f64) -> f64 {
    let (mut t0, mut t1) = (0.0f64, max_t);
    let fx = o[0] - cx;
    let fz = o[2] - cz;
    let a = d[0] * d[0] + d[2] * d[2];
    let c = fx * fx + fz * fz - r * r;
    if a < 1e-12 {
        if c > 0.0 {
            return -1.0;
        }
    } else {
        let b = fx * d[0] + fz * d[2];
        let disc = b * b - a * c;
        if disc < 0.0 {
            return -1.0;
        }
        let s = disc.sqrt();
        t0 = t0.max((-b - s) / a);
        t1 = t1.min((-b + s) / a);
    }
    if d[1].abs() < 1e-12 {
        if o[1] < y0 || o[1] > y1 {
            return -1.0;
        }
    } else {
        let mut a2 = (y0 - o[1]) / d[1];
        let mut b2 = (y1 - o[1]) / d[1];
        if a2 > b2 {
            std::mem::swap(&mut a2, &mut b2);
        }
        t0 = t0.max(a2);
        t1 = t1.min(b2);
    }
    if t0 <= t1 { t0 } else { -1.0 }
}

/// The ray against an upright box: `o`'s footprint (turned), from `y0` up to `y1`.
pub fn ray_prism(og: [f64; 3], d: [f64; 3], max_t: f64, o: &Obb, y0: f64, y1: f64) -> f64 {
    let Some((ta, tb)) = clip_seg(o, og[0], og[2], d[0] * max_t, d[2] * max_t) else { return -1.0 };
    let Some((i0, _)) = lin_between(og[1] + d[1] * max_t * ta, og[1] + d[1] * max_t * tb, y0, y1) else { return -1.0 };
    (ta + (tb - ta) * i0) * max_t
}

/// Ray vs AABB in 2D, returns entry distance or -1.
#[allow(clippy::too_many_arguments)]
pub fn ray_slab(ox: f64, oz: f64, dx: f64, dz: f64, min_x: f64, min_z: f64, max_x: f64, max_z: f64) -> f64 {
    let mut tmin = f64::NEG_INFINITY;
    let mut tmax = f64::INFINITY;
    if dx.abs() < 1e-9 {
        if ox < min_x || ox > max_x {
            return -1.0;
        }
    } else {
        let mut t1 = (min_x - ox) / dx;
        let mut t2 = (max_x - ox) / dx;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        tmin = tmin.max(t1);
        tmax = tmax.min(t2);
    }
    if dz.abs() < 1e-9 {
        if oz < min_z || oz > max_z {
            return -1.0;
        }
    } else {
        let mut t1 = (min_z - oz) / dz;
        let mut t2 = (max_z - oz) / dz;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        tmin = tmin.max(t1);
        tmax = tmax.min(t2);
    }
    if tmax < tmin.max(0.0) {
        return -1.0;
    }
    if tmin < 0.0 { 0.0 } else { tmin }
}

/// Ray vs circle in 2D. Returns entry distance or -1.
pub fn ray_circle(ox: f64, oz: f64, dx: f64, dz: f64, cx: f64, cz: f64, r: f64) -> f64 {
    let fx = ox - cx;
    let fz = oz - cz;
    let b = fx * dx + fz * dz;
    let c = fx * fx + fz * fz - r * r;
    let disc = b * b - c;
    if disc < 0.0 {
        return -1.0;
    }
    let s = disc.sqrt();
    let t = -b - s;
    if t >= 0.0 {
        return t;
    }
    if -b + s >= 0.0 { 0.0 } else { -1.0 }
}

/// Ray vs oriented box (yaw-rotated, half extents hw × hl). Returns entry distance or -1.
#[allow(clippy::too_many_arguments)]
pub fn ray_obb(ox: f64, oz: f64, dx: f64, dz: f64, cx: f64, cz: f64, yaw: f64, hw: f64, hl: f64) -> f64 {
    let c = yaw.cos();
    let s = yaw.sin();
    let px = ox - cx;
    let pz = oz - cz;
    let lox = px * c - pz * s;
    let loz = px * s + pz * c;
    let ldx = dx * c - dz * s;
    let ldz = dx * s + dz * c;
    ray_slab(lox, loz, ldx, ldz, -hw, -hl, hw, hl)
}

/// Penetration info from [`circle_obb`]: the unit way out (world) and how deep.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pen {
    pub x: f64,
    pub z: f64,
    pub depth: f64,
}

/// Is a circle (with radius) inside a yaw-rotated box? Fills `out` with penetration info.
#[allow(clippy::too_many_arguments)]
pub fn circle_obb(px: f64, pz: f64, r: f64, cx: f64, cz: f64, yaw: f64, hw: f64, hl: f64, out: Option<&mut Pen>) -> bool {
    let c = yaw.cos();
    let s = yaw.sin();
    let dx = px - cx;
    let dz = pz - cz;
    let lx = dx * c - dz * s;
    let lz = dx * s + dz * c;
    let qx = (-hw).max(lx.min(hw));
    let qz = (-hl).max(lz.min(hl));
    let mut nx = lx - qx;
    let mut nz = lz - qz;
    let d2 = nx * nx + nz * nz;
    if d2 >= r * r {
        return false;
    }
    if let Some(out) = out {
        let depth;
        if d2 > 1e-9 {
            let d = d2.sqrt();
            nx /= d;
            nz /= d;
            depth = r - d;
        } else {
            let ex = hw - lx.abs();
            let ez = hl - lz.abs();
            if ex < ez {
                nx = if crate::sim::consts::js_sign(lx) == 0.0 { 1.0 } else { crate::sim::consts::js_sign(lx) };
                nz = 0.0;
                depth = ex + r;
            } else {
                nx = 0.0;
                nz = if crate::sim::consts::js_sign(lz) == 0.0 { 1.0 } else { crate::sim::consts::js_sign(lz) };
                depth = ez + r;
            }
        }
        out.x = nx * c + nz * s;
        out.z = -nx * s + nz * c;
        out.depth = depth;
    }
    true
}
