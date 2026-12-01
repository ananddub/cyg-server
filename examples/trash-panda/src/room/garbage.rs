//! Garbage Day (port of `GarbageDay.ts`): once a round, the garbage truck brings the golden dumpster to town.
//!
//! Some way into the round (`GARBAGE_AT_S`) the server picks a spot by a lane inside the NEXT circle (so it's
//! still safe when it gets there), near its middle, and announces it. The truck drives in from the edge of the
//! map (waiting at the level crossing for the trains), pulls up, beeps, and its side-loader puts the dumpster
//! down by the kerb. Padlocked for a while (everyone heads there), it then bursts open: a fountain of loose
//! loot. The truck drives off out of town. Steal it on the way and the dumpster tips off right there.
//!
//! All the clients get is `GarbageSt` (the phase and the spot) and the truck as a car.

use std::collections::BTreeMap;

use crate::sim::consts::*;
use crate::sim::geom::{line_at, make_line, Line, LinePoint, P2};
use crate::sim::layout::EDGE_SPOKE;
use crate::sim::lanes::{join_lines, offset_line, trim};
use crate::sim::rng::{mulberry32, Mulberry32};
use crate::sim::step::{collide_car_static, wrap_angle, CoastPose, SeenCar, CRATE_ID};
use crate::sim::town::{circle_obb, Pen, Town};
use crate::sim::train::{train_car_pose, CarPose, TRAIN_SLOTS};

use crate::room::game::TownRoom;
use crate::state::ids::*;
use crate::state::model::LOOSE_KEY0;
use crate::room::msg::{icon, ServerMsg};
use crate::room::poles::PoleView;
use crate::room::traffic::nearest_on;

/// The truck comes in from, and goes off at, this far inside the map's edge (m).
const EDGE_IN: f64 = 5.0;
/// Where the truck waits while it isn't Garbage Day: far off the map, out of everyone's view.
const TRUCK_HOME: (f64, f64) = (0.0, -900.0);
/// The dumpster goes down this far right of the lane's middle (m), level with the truck's lift (this far back of its middle).
const DUMP_RIGHT: f64 = 2.0;
const DUMP_BACK: f64 = 0.8;

/// A spoke road out of town: its lane in (from the map's edge to the ring road) and its lane out.
#[derive(Debug, Clone)]
pub struct Spoke {
    pub ring: usize,
    pub lane_in: Line,
    pub lane_out: Line,
}

/// Where the truck is going and how.
#[derive(Debug, Clone)]
pub struct Drive {
    pub route: Line,
    pub s: f64,
    pub crossings: Vec<f64>,
    pub speed: f64,
    pub blocked_for: f64,
    pub honk_at: f64,
    pub progress_at: f64,
    pub progress_s: f64,
    pub leaving: bool,
}

#[derive(Debug, Clone)]
pub struct GarbageRt {
    pub phase: i32,
    pub x: f64,
    pub z: f64,
    pub yaw: f64,
    pub at: f64,
    /// The truck's car id (0: not made yet).
    pub truck: i32,
    pub spokes: Vec<Spoke>,
    pub start_at: f64,
    pub drive: Option<Drive>,
    /// The lane and arc length the truck pulls up at.
    pub stop: Option<(usize, f64)>,
    pub rand: Mulberry32,
}

impl GarbageRt {
    pub fn new(town: &Town) -> Self {
        GarbageRt { phase: garbage_phase::NONE, x: 0.0, z: 0.0, yaw: 0.0, at: 0.0, truck: 0, spokes: build_spokes(town), start_at: 0.0, drive: None, stop: None, rand: mulberry32(0x06a7_ba6e) }
    }
}

/// Every spoke road (the edges of town the truck comes in by and leaves by).
fn build_spokes(town: &Town) -> Vec<Spoke> {
    let roads = &town.city.roads;
    let mut out = Vec::new();
    for e in &roads.edges {
        if e.flags & EDGE_SPOKE == 0 {
            continue;
        }
        let outer = if roads.nodes[e.b].kind.as_deref() == Some("edge") { e.b } else { e.a };
        let ring = if outer == e.b { e.a } else { e.b };
        let inward: Vec<P2> = if outer == e.a { e.pts.clone() } else { e.pts.iter().rev().copied().collect() };
        let r = roads.nodes[ring].r;
        let l_in = make_line(offset_line(&inward, LANE_OFFSET));
        let rev: Vec<P2> = inward.iter().rev().copied().collect();
        let l_out = make_line(offset_line(&rev, LANE_OFFSET));
        // (from, and to, a little inside the map's edge: past it, its walls would hold the truck back)
        let inside = |l: &Line, s: f64| {
            let mut q = LinePoint::default();
            line_at(l, s, &mut q);
            q.x.abs().max(q.z.abs()) <= MAP_HALF - EDGE_IN
        };
        let mut s0 = 0.0;
        while s0 < l_in.len && !inside(&l_in, s0) {
            s0 += 0.5;
        }
        let mut s1 = l_out.len;
        while s1 > 0.0 && !inside(&l_out, s1) {
            s1 -= 0.5;
        }
        out.push(Spoke { ring, lane_in: make_line(trim(&l_in, s0, l_in.len - r)), lane_out: make_line(trim(&l_out, r, s1)) });
    }
    out
}

/// Points of `b` after those of `a`, without repeating the joint.
fn concat(a: &[P2], b: &[P2]) -> Vec<P2> {
    let mut out = a.to_vec();
    for q in b {
        match out.last() {
            Some(l) if (l.x - q.x).powi(2) + (l.z - q.z).powi(2) <= 1e-4 => {}
            _ => out.push(*q),
        }
    }
    out
}

/// The part of `l` from arc length `s0` to `s1`, as points.
fn sub_line(l: &Line, s0: f64, s1: f64) -> Vec<P2> {
    let mut out = Vec::new();
    let mut p = LinePoint::default();
    line_at(l, s0, &mut p);
    out.push(P2 { x: p.x, z: p.z });
    for i in 1..l.pts.len().saturating_sub(1) {
        if l.cum[i] > s0 && l.cum[i] < s1 {
            out.push(l.pts[i]);
        }
    }
    line_at(l, s1, &mut p);
    out.push(P2 { x: p.x, z: p.z });
    out
}

/// Cheapest way through the lanes from any of `starts` (lane index → cost to reach its start) to the end
/// condition `goal` (lane index → extra cost to finish from its start, or infinity). The lane indices, in order.
fn cheapest(town: &Town, starts: &BTreeMap<usize, f64>, goal: impl Fn(usize) -> f64) -> Option<Vec<usize>> {
    let mut dist: BTreeMap<usize, f64> = starts.clone();
    let mut prev: BTreeMap<usize, usize> = BTreeMap::new();
    let mut open: Vec<usize> = starts.keys().copied().collect();
    let (mut best, mut best_lane) = (f64::INFINITY, None);
    while !open.is_empty() {
        let (mut ui, mut du) = (0, f64::INFINITY);
        for (i, &k) in open.iter().enumerate() {
            let d = dist[&k];
            if d < du {
                du = d;
                ui = i;
            }
        }
        let u = open.remove(ui);
        if du >= best {
            break;
        }
        let g = goal(u);
        if du + g < best {
            best = du + g;
            best_lane = Some(u);
        }
        let len = town.lanes[u].line.len;
        for &v in &town.lanes[u].next {
            let dv = du + len + 6.0;
            if dv < dist.get(&v).copied().unwrap_or(f64::INFINITY) {
                dist.insert(v, dv);
                prev.insert(v, u);
                if !open.contains(&v) {
                    open.push(v);
                }
            }
        }
    }
    let mut path = vec![best_lane?];
    while let Some(&p) = prev.get(&path[0]) {
        path.insert(0, p);
        if path.len() > town.lanes.len() {
            break;
        }
    }
    Some(path)
}

/// The lanes `path` driven end to end, joined through their junctions (the first from `s0`, the last to `s1`).
fn lane_route(town: &Town, path: &[usize], s0: f64, s1: f64) -> Vec<P2> {
    let mut pts: Vec<P2> = Vec::new();
    for (k, &li) in path.iter().enumerate() {
        let l = &town.lanes[li].line;
        let part = sub_line(l, if k == 0 { s0 } else { 0.0 }, if k == path.len() - 1 { s1 } else { l.len });
        if k > 0 {
            pts = concat(&pts, &join_lines(&town.lanes[path[k - 1]].line, l).pts);
        }
        pts = concat(&pts, &part);
    }
    pts
}

/// Where a truck at (x, z) facing `yaw` puts the dumpster down: by the kerb on its right, level with its lift,
/// lying along the street and facing across it.
pub fn dump_spot(x: f64, z: f64, yaw: f64) -> (f64, f64, f64) {
    let (fx, fz) = (yaw.sin(), yaw.cos());
    // (local +X is a car's left: its right is −X)
    let (rx, rz) = (-yaw.cos(), yaw.sin());
    (x + rx * DUMP_RIGHT - fx * DUMP_BACK, z + rz * DUMP_RIGHT - fz * DUMP_BACK, yaw + std::f64::consts::FRAC_PI_2)
}

fn lp(l: &Line, s: f64) -> LinePoint {
    let mut p = LinePoint::default();
    line_at(l, s, &mut p);
    p
}

/// The lane nearest (x, z) heading about `yaw` (within 6 m), and how far along it.
fn nearest_lane(town: &Town, x: f64, z: f64, yaw: f64) -> Option<(usize, f64)> {
    let mut best = None;
    let mut best_d = 36.0;
    for (i, l) in town.lanes.iter().enumerate() {
        let s = nearest_on(&l.line, x, z, 0.0, l.line.len);
        let p = lp(&l.line, s);
        let d = (p.x - x).powi(2) + (p.z - z).powi(2);
        if d < best_d && (p.dx.atan2(p.dz) - yaw).cos() > 0.3 {
            best_d = d;
            best = Some((i, s));
        }
    }
    best
}

impl TownRoom {
    fn truck_idx(&self) -> Option<usize> {
        usize::try_from(self.garbage.truck - 1).ok().filter(|&i| i < self.cars.len())
    }

    /// The truck, made once when the room is (its id never changes), waiting off the map.
    pub fn garbage_ensure_truck(&mut self) {
        if self.truck_idx().is_some_and(|i| self.cars[i].kind == CAR_GARBAGE) {
            return;
        }
        let id = self.new_car(CAR_GARBAGE, TRUCK_HOME.0, TRUCK_HOME.1, 0.0);
        self.garbage.truck = id;
        self.car_mut(id).unwrap().truck = true;
        self.garbage_park();
    }

    /// Whoever drives the truck or rides its roof is put off it (it's going somewhere they can't follow).
    fn garbage_evict(&mut self, car: i32) {
        for p in self.players.values_mut() {
            if (p.motion.mode == mode::DRIVING || p.motion.mode == mode::ROOF) && p.motion.veh == car {
                p.motion.mode = mode::FOOT;
                p.motion.veh = -1;
                p.motion.vy = 0.0;
                p.motion.grounded = false;
                p.motion.y = p.motion.y.max(0.0);
                p.life = p.life.wrapping_add(1);
            }
        }
    }

    /// The truck off the map again, mended, and nothing moves it there.
    fn garbage_park(&mut self) {
        let Some(i) = self.truck_idx() else { return };
        let id = self.cars[i].id;
        self.garbage_evict(id);
        let now = self.now;
        let c = &mut self.cars[i];
        c.home = true;
        c.x = TRUCK_HOME.0;
        c.z = TRUCK_HOME.1;
        c.y = 0.0;
        c.yaw = 0.0;
        c.vx = 0.0;
        c.vz = 0.0;
        c.steer = 0.0;
        c.lights = 0;
        c.driver = NOBODY;
        c.state = 0;
        c.hp = CAR_MAX_HP;
        c.siren = false;
        c.siren_until = 0.0;
        c.vy = 0.0;
        c.yaw_rate = 0.0;
        c.ai = None;
        c.idle_since = now;
        c.burn_until = 0.0;
        c.wreck_until = 0.0;
        c.last_hit_by = NOBODY;
        self.garbage.drive = None;
    }

    /// The golden dumpster as the shared step sees it (solid, stood on), once it's down on the street.
    pub fn garbage_crate(&self) -> Option<SeenCar> {
        let g = &self.garbage;
        if g.phase != garbage_phase::LOCKED && g.phase != garbage_phase::OPEN {
            return None;
        }
        Some(SeenCar {
            pose: CarPose { x: g.x, z: g.z, yaw: g.yaw, vx: 0.0, vz: 0.0, half_l: DUMPSTER_HD, half_w: DUMPSTER_HW, roof: DUMPSTER_H },
            id: CRATE_ID,
            kind: CAR_GARBAGE,
            driven: false,
            wreck: true,
        })
    }

    /// The round went live (at `go_at`): Garbage Day comes this long after.
    pub fn garbage_on_go(&mut self, go_at: f64, pace: f64) {
        self.garbage.start_at = go_at + (GARBAGE_AT_S * 1000.0) / if pace != 0.0 { pace } else { 1.0 };
    }

    /// A new round, or warmup: no truck in town, no dumpster.
    pub fn garbage_reset(&mut self) {
        let g = &mut self.garbage;
        g.start_at = 0.0;
        g.stop = None;
        g.phase = garbage_phase::NONE;
        g.x = 0.0;
        g.z = 0.0;
        g.yaw = 0.0;
        g.at = 0.0;
        // (someone driving it gets out first: `reset_world` released every car)
        self.garbage_park();
    }

    /// Dev hook: Garbage Day now.
    pub fn garbage_start_now(&mut self) {
        if self.garbage.phase == garbage_phase::NONE {
            self.garbage_begin();
        }
    }

    pub fn garbage_step(&mut self, dt: f64) {
        let now = self.now;
        if self.garbage.phase == garbage_phase::NONE && self.round.phase == round_phase::LIVE && self.garbage.start_at > 0.0 && now >= self.garbage.start_at {
            self.garbage.start_at = 0.0;
            self.garbage_begin();
        }
        let Some(ti) = self.truck_idx() else { return };
        // (no Garbage Day on, and it isn't home: off it goes)
        if self.garbage.phase == garbage_phase::NONE && !self.cars[ti].home {
            self.garbage_park();
            return;
        }
        let ours = self.cars[ti].driver == NPC_DRIVER && self.cars[ti].state == 0;
        match self.garbage.phase {
            garbage_phase::COMING => {
                // stolen, wrecked or hopelessly stuck on the way: the dumpster tips off right where it is
                if !ours {
                    self.garbage_drop_here(ti);
                } else if self.garbage_drive_on(ti, dt) {
                    self.garbage.phase = garbage_phase::LOWERING;
                    self.garbage.at = now;
                    let (x, z) = (self.cars[ti].x, self.cars[ti].z);
                    self.broadcast_near(&ServerMsg::Garbage { e: 0 }, x, z, NEAR_EVENTS * 1.5, None);
                } else if self.garbage.drive.as_ref().is_some_and(|d| now - d.progress_at > 15000.0) {
                    self.garbage_drop_here(ti);
                }
            }
            garbage_phase::LOWERING => {
                if ours {
                    self.garbage_hold_still(ti);
                }
                if now >= self.garbage.at + GARBAGE_BEEP_S * 1000.0 + GARBAGE_LOWER_MS {
                    self.garbage.phase = garbage_phase::LOCKED;
                    self.garbage.at = now + GARBAGE_LOCK_MS;
                    // whoever stands where it came down is shoved out of its way by their own step (it's solid now)
                }
            }
            garbage_phase::LOCKED => {
                if now >= self.garbage.at {
                    self.garbage_burst();
                }
            }
            _ => {}
        }

        // after the drop: off out of town, then off the map (or, stuck for good somewhere, home as soon as
        // nobody's near enough to see it go)
        if self.garbage.phase >= garbage_phase::LOCKED && ours {
            if !self.garbage.drive.as_ref().is_some_and(|d| d.leaving) {
                self.garbage_plan_exit(ti);
            }
            if self.garbage.drive.is_some() {
                if self.garbage_drive_on(ti, dt) {
                    let id = self.cars[ti].id;
                    let ridden = self.players.values().any(|q| q.motion.mode == mode::ROOF && q.motion.veh == id);
                    if !ridden {
                        self.garbage_park();
                    }
                } else if self.garbage.drive.as_ref().is_some_and(|d| now - d.progress_at > 20000.0) && self.garbage_unseen(self.cars[ti].x, self.cars[ti].z) {
                    self.garbage_park();
                }
            }
        }
        // a wreck that burnt out, out of everyone's way: home
        if let Some(ti) = self.truck_idx() {
            let c = &self.cars[ti];
            if c.state == 2 && now >= c.wreck_until && !self.has_riders(c.id) {
                self.garbage_park();
            }
        }
    }

    /// Nobody in the round within sight of (x, z).
    fn garbage_unseen(&self, x: f64, z: f64) -> bool {
        !self.players.iter().any(|(sid, q)| q.motion.mode != mode::DEAD && self.is_playing(*sid) && (q.motion.x - x).powi(2) + (q.motion.z - z).powi(2) < 70.0 * 70.0)
    }

    // ------------------------------------------------------------------ the plan
    /// Garbage Day: where the dumpster goes, the truck's way there, and it's off.
    fn garbage_begin(&mut self) {
        let Some(target) = self.garbage_pick_stop() else { return };
        let Some(ti) = self.truck_idx() else { return };
        let town = self.town.clone();
        // in by the spoke road whose way to the stop is shortest
        let mut best: Option<(f64, Vec<P2>)> = None;
        for sp in &self.garbage.spokes {
            let mut starts = BTreeMap::new();
            for (i, l) in town.lanes.iter().enumerate() {
                if l.from == sp.ring {
                    starts.insert(i, join_lines(&sp.lane_in, &l.line).len);
                }
            }
            let Some(path) = cheapest(&town, &starts, |li| if li == target.0 { target.1 } else { f64::INFINITY }) else { continue };
            let cost = sp.lane_in.len + path[..path.len() - 1].iter().map(|&li| town.lanes[li].line.len).sum::<f64>() + target.1;
            if best.as_ref().is_some_and(|b| cost >= b.0) {
                continue;
            }
            let first = &town.lanes[path[0]].line;
            let route = concat(&concat(&sp.lane_in.pts, &join_lines(&sp.lane_in, first).pts), &lane_route(&town, &path, 0.0, target.1));
            best = Some((cost, route));
        }
        let Some((_, route)) = best else { return };
        self.garbage.stop = Some(target);
        let route = make_line(route);
        self.garbage_start_drive(route.clone(), false);
        // the truck at the start of its way in (nobody still in it or on it)
        let id = self.cars[ti].id;
        self.garbage_evict(id);
        let p = lp(&route, 0.0);
        let c = &mut self.cars[ti];
        c.home = false;
        c.x = p.x;
        c.z = p.z;
        c.y = 0.0;
        c.yaw = p.dx.atan2(p.dz);
        c.vx = 0.0;
        c.vz = 0.0;
        c.state = 0;
        c.hp = CAR_MAX_HP;
        c.driver = NPC_DRIVER;
        // its beacons going round the whole way
        c.siren = true;
        c.siren_until = f64::INFINITY;
        c.vy = 0.0;
        c.yaw_rate = 0.0;
        c.ai = None;
        // where it'll come down, for the minimap
        let p = lp(&town.lanes[target.0].line, target.1);
        let spot = dump_spot(p.x, p.z, p.dx.atan2(p.dz));
        self.garbage_set_spot(spot);
        self.garbage.phase = garbage_phase::COMING;
        self.garbage.at = self.now;
        self.feed("GARBAGE DAY! The truck's bringing the golden dumpster".into(), icon::GARBAGE);
    }

    /// The dumpster's spot, at float32: what every client decodes, so the box they stand on is the server's.
    fn garbage_set_spot(&mut self, s: (f64, f64, f64)) {
        let g = &mut self.garbage;
        g.x = f64::from(s.0 as f32);
        g.z = f64::from(s.1 as f32);
        g.yaw = f64::from(s.2 as f32);
    }

    /// Where the truck pulls up: by a lane well inside the next circle (and the one it's in now), near the next
    /// circle's middle, on a straight bit of a full-width street, with room by the kerb.
    fn garbage_pick_stop(&mut self) -> Option<(usize, f64)> {
        let town = self.town.clone();
        let z = self.round.zone;
        let (cx, cz) = (z.x1, z.z1);
        let r = if z.r1 > 0.0 { z.r1 } else { z.r0 };
        let zone = self.round.zs;
        // a random point in the inner part of the next circle, and the best spot near it
        let a = self.garbage.rand.next_f64() * std::f64::consts::PI * 2.0;
        let d = self.garbage.rand.next_f64().sqrt() * r * 0.35;
        let (ax, az) = (cx + a.cos() * d, cz + a.sin() * d);
        let mut best = None;
        let mut best_d = f64::INFINITY;
        for (li, l) in town.lanes.iter().enumerate() {
            if town.city.roads.edges[l.edge].half < 5.0 || l.line.len < 24.0 {
                continue;
            }
            let mut k = 0;
            loop {
                let s = 8.0 + 3.0 * f64::from(k);
                if s > l.line.len - 8.0 {
                    break;
                }
                k += 1;
                let p = lp(&l.line, s);
                let (x, zz) = (p.x, p.z);
                if (x - cx).hypot(zz - cz) > r - 30.0f64.min(r * 0.5) {
                    continue;
                }
                if (x - zone.x).hypot(zz - zone.z) > zone.r - 25.0 {
                    continue;
                }
                // straight here (the truck and the dumpster both lie along it)
                let yaw = p.dx.atan2(p.dz);
                let p0 = lp(&l.line, s - 6.0);
                let p1 = lp(&l.line, s + 6.0);
                if wrap_angle(p1.dx.atan2(p1.dz) - p0.dx.atan2(p0.dz)).abs() > 0.12 {
                    continue;
                }
                let spot = dump_spot(x, zz, yaw);
                if !town.room_at(spot.0, spot.1, 0.0, 1.25) || town.ground_height(spot.0, spot.1, 1.0).abs() > 0.3 {
                    continue;
                }
                if town.city.crossings.iter().any(|c| (c.x - x).hypot(c.z - zz) < 14.0) {
                    continue;
                }
                let dd = (x - ax).powi(2) + (zz - az).powi(2);
                if dd < best_d {
                    best_d = dd;
                    best = Some((li, s));
                }
            }
        }
        best
    }

    /// Out of town from where the truck stopped (or the lane nearest it): along it, by the nearest spoke road,
    /// to the map's edge.
    fn garbage_plan_exit(&mut self, ti: usize) {
        let town = self.town.clone();
        let c = &self.cars[ti];
        let stop = self.garbage.stop.or_else(|| nearest_lane(&town, c.x, c.z, c.yaw));
        let Some(stop) = stop else {
            self.garbage_park();
            return;
        };
        let mut starts = BTreeMap::new();
        starts.insert(stop.0, -stop.1);
        let mut ends: BTreeMap<usize, usize> = BTreeMap::new();
        for (si, sp) in self.garbage.spokes.iter().enumerate() {
            for (i, l) in town.lanes.iter().enumerate() {
                if l.to == sp.ring {
                    ends.entry(i).or_insert(si);
                }
            }
        }
        let spokes = &self.garbage.spokes;
        let Some(path) = cheapest(&town, &starts, |li| ends.get(&li).map_or(f64::INFINITY, |&si| town.lanes[li].line.len + spokes[si].lane_out.len)) else { return };
        let sp = &spokes[ends[path.last().unwrap()]];
        let last = &town.lanes[*path.last().unwrap()].line;
        let pts = concat(&concat(&lane_route(&town, &path, stop.1, last.len), &join_lines(last, &sp.lane_out).pts), &sp.lane_out.pts);
        self.garbage_start_drive(make_line(pts), true);
    }

    fn garbage_start_drive(&mut self, route: Line, leaving: bool) {
        // the level crossings on the way (the truck waits there for the trains)
        let mut crossings = Vec::new();
        for c in &self.town.city.crossings {
            let s = nearest_on(&route, c.x, c.z, 0.0, route.len);
            let p = lp(&route, s);
            if (p.x - c.x).hypot(p.z - c.z) < 4.0 {
                crossings.push(s);
            }
        }
        self.garbage.drive = Some(Drive { route, s: 0.0, crossings, speed: 0.0, blocked_for: 0.0, honk_at: 0.0, progress_at: self.now, progress_s: 0.0, leaving });
    }

    // ------------------------------------------------------------------ driving
    /// The truck on along its way (pure pursuit, slower round bends, stopping for whatever's in front of it, a
    /// while, then nudging through: it's the biggest thing on the road). True once it's there.
    fn garbage_drive_on(&mut self, ti: usize, dt: f64) -> bool {
        let now = self.now;
        let Some(mut d) = self.garbage.drive.take() else { return false };
        let (cx, cz, cyaw) = (self.cars[ti].x, self.cars[ti].z, self.cars[ti].yaw);
        d.s = nearest_on(&d.route, cx, cz, d.s - 3.0, d.s + 8.0);
        if d.s - d.progress_s > 2.0 {
            d.progress_s = d.s;
            d.progress_at = now;
        }
        let left = d.route.len - d.s;
        if left < 0.4 && d.speed < 0.6 {
            self.garbage.drive = Some(d);
            self.garbage_hold_still(ti);
            return true;
        }
        let a = lp(&d.route, d.s + 2.0);
        let b = lp(&d.route, d.s + 16.0);
        let bend = wrap_angle(b.dx.atan2(b.dz) - a.dx.atan2(a.dz)).abs();
        let c = lp(&d.route, d.route.len.min(d.s + if bend > 0.5 { 5.0 } else { 8.0 }));
        let desired = if left < 1.5 { c.dx.atan2(c.dz) } else { (c.x - cx).atan2(c.z - cz) };
        let err = wrap_angle(desired - cyaw);
        let mut target = if err.abs() > 0.4 { 4.0 } else if bend > 0.5 { 6.0 } else { GARBAGE_SPEED };
        // pulling up: easing to a stop right there
        target = target.min((2.0 * 2.5 * (left - 0.2).max(0.0)).sqrt() + 0.2);
        // a train coming through the crossing ahead: wait for it
        if d.crossings.iter().any(|&cs| cs > d.s && cs - d.s < 22.0) && !self.garbage_crossing_clear(&d) {
            target = 0.0;
        }
        // something in the way: stop and honk; after a while, crawl on through it
        if self.garbage_blocked(ti) {
            d.blocked_for += dt;
            if now > d.honk_at {
                let id = self.cars[ti].id;
                self.broadcast_near(&ServerMsg::Honk { id }, cx, cz, NEAR_EVENTS, None);
                d.honk_at = now + 1800.0 + self.rand() * 1500.0;
            }
            target = target.min(if d.blocked_for > 3.0 { 1.5 } else { 0.0 });
        } else {
            d.blocked_for = 0.0;
        }

        let acc = if target > d.speed { 3.0 } else { 7.0 };
        let town = self.town.clone();
        let car = &mut self.cars[ti];
        car.lights = if target < d.speed - 0.5 { car_light::BRAKE } else { 0 };
        d.speed += (target - d.speed).clamp(-acc * dt, acc * dt);
        let max_turn = 1.4 * dt * (d.speed / 3.0).min(1.0);
        car.yaw += err.clamp(-max_turn, max_turn);
        car.vx = car.yaw.sin() * d.speed;
        car.vz = car.yaw.cos() * d.speed;
        car.x += car.vx * dt;
        car.z += car.vz * dt;
        car.y = 0.0;
        car.steer = (err * 2.0).clamp(-1.0, 1.0);
        // (out on the spokes past the map's edge it's open country: no walls to keep to)
        if car.x.abs() < MAP_HALF - 2.0 && car.z.abs() < MAP_HALF - 2.0 {
            let mut pose = CoastPose { x: car.x, y: car.y, z: car.z, vx: car.vx, vz: car.vz, yaw: car.yaw };
            let mut poles = PoleView { town: &town, down: &mut self.poles.down };
            collide_car_static(&town, &mut pose, car.kind, None, Some(&mut poles));
            car.x = pose.x;
            car.z = pose.z;
            car.vx = pose.vx;
            car.vz = pose.vz;
            car.yaw = pose.yaw;
        }
        self.garbage.drive = Some(d);
        false
    }

    fn garbage_hold_still(&mut self, ti: usize) {
        if let Some(d) = self.garbage.drive.as_mut() {
            d.speed = 0.0;
        }
        let c = &mut self.cars[ti];
        c.vx = 0.0;
        c.vz = 0.0;
        c.steer = 0.0;
        c.lights = car_light::BRAKE;
    }

    /// No train near the level crossings just ahead, now or in the next few seconds.
    fn garbage_crossing_clear(&self, d: &Drive) -> bool {
        let mut tp = CarPose::default();
        for &cs in &d.crossings {
            if cs <= d.s || cs - d.s > 22.0 {
                continue;
            }
            let p = lp(&d.route, cs);
            let mut t = 0.0;
            while t <= 5000.0 {
                for slot in 0..TRAIN_SLOTS {
                    train_car_pose(slot, self.now + t, &mut tp);
                    if (tp.x - p.x).hypot(tp.z - p.z) < tp.half_l + 9.0 {
                        return false;
                    }
                }
                t += 500.0;
            }
        }
        true
    }

    /// Is something (a raccoon on foot, a car, a townsperson) just in front of the truck?
    fn garbage_blocked(&self, ti: usize) -> bool {
        let car = &self.cars[ti];
        let t = CAR_TYPES[car.kind];
        let (fx, fz) = (car.yaw.sin(), car.yaw.cos());
        let ahead = |x: f64, z: f64| {
            let (dx, dz) = (x - car.x, z - car.z);
            let (a, l) = (dx * fx + dz * fz, dx * -fz + dz * fx);
            a > t.half_l - 0.5 && a < t.half_l + 6.0 && l.abs() < t.half_w + 0.6
        };
        for p in self.players.values() {
            let m = p.motion.mode;
            if m == mode::DEAD || m == mode::GULL || m == mode::SEWER || p.motion.y > 2.5 {
                continue;
            }
            if (m == mode::DRIVING || m == mode::ROOF) && p.motion.veh == car.id {
                continue;
            }
            if ahead(p.motion.x, p.motion.z) {
                return true;
            }
        }
        self.cars.iter().any(|o| o.id != car.id && ahead(o.x, o.z)) || self.npcs.iter().any(|n| n.state <= 1 && ahead(n.x, n.z))
    }

    // ------------------------------------------------------------------ the dumpster
    /// The truck didn't make it to the stop (stolen, wrecked, stuck): the dumpster comes off where it is, by the
    /// kerb if there's room.
    fn garbage_drop_here(&mut self, ti: usize) {
        let town = self.town.clone();
        let car = &self.cars[ti];
        let mut spot = dump_spot(car.x, car.z, car.yaw);
        if !town.room_at(spot.0, spot.1, 0.0, 1.2) || town.ground_height(spot.0, spot.1, 1.0).abs() > 0.3 {
            // behind it, then
            let hl = CAR_TYPES[car.kind].half_l;
            let (bx, bz) = (car.x - car.yaw.sin() * (hl + 1.4), car.z - car.yaw.cos() * (hl + 1.4));
            spot = (bx, bz, car.yaw + std::f64::consts::FRAC_PI_2);
            if !town.room_at(bx, bz, 0.0, 1.2) {
                spot = (self.garbage.x, self.garbage.z, self.garbage.yaw);
            }
        }
        self.garbage_set_spot(spot);
        // (no beeping: it just falls off)
        self.garbage.phase = garbage_phase::LOWERING;
        self.garbage.at = self.now - GARBAGE_BEEP_S * 1000.0;
        self.garbage.drive = None;
        self.garbage.stop = None;
        self.feed("The golden dumpster fell off the truck!".into(), icon::DUMPSTER);
    }

    /// Padlock off: the loot fountains out of it, into a ring round it.
    fn garbage_burst(&mut self) {
        let now = self.now;
        self.garbage.phase = garbage_phase::OPEN;
        self.garbage.at = now;
        let town = self.town.clone();
        let (gx, gz, gyaw) = (self.garbage.x, self.garbage.z, self.garbage.yaw);
        let from = (gx, DUMPSTER_H + 0.2, gz);
        let n = GARBAGE_LOOT.len();
        let turn = self.garbage.rand.next_f64() * std::f64::consts::PI * 2.0;
        for (k, &kind) in GARBAGE_LOOT.iter().enumerate() {
            let mut spot: Option<(f64, f64, f64)> = None;
            let mut tries = 0;
            while tries < 10 && spot.is_none() {
                let a = turn + (k as f64 / n as f64) * std::f64::consts::PI * 2.0 + (self.garbage.rand.next_f64() - 0.5) * 0.5 + f64::from(tries) * 0.7;
                let r = GARBAGE_LOOT_R[0] + (GARBAGE_LOOT_R[1] - GARBAGE_LOOT_R[0]) * if tries > 4 { 0.2 } else { self.garbage.rand.next_f64() };
                tries += 1;
                let (x, z) = (gx + a.cos() * r, gz + a.sin() * r);
                if x.abs() > MAP_HALF - 4.0 || z.abs() > MAP_HALF - 4.0 {
                    continue;
                }
                if !town.room_at(x, z, 0.0, 0.45) || circle_obb(x, z, 0.5, gx, gz, gyaw, DUMPSTER_HW, DUMPSTER_HD, Some(&mut Pen::default())) {
                    continue;
                }
                let y = town.ground_height(x, z, 0.5);
                if y > 0.5 {
                    continue;
                }
                spot = Some((x, y, z));
            }
            let spot = spot.unwrap_or((gx + (turn + k as f64).cos() * 1.6, 0.0, gz + (turn + k as f64).sin() * 1.6));
            self.loot_add(kind, from, spot, now + LOOSE_FLIGHT_MS + k as f64 * 70.0, NOBODY);
        }
        self.feed("The golden dumpster burst open!".into(), icon::DUMPSTER);
        debug_assert!(LOOSE_KEY0 > 0);
    }

    /// A car (AI or free) that ran into the dumpster: out of it again (the shared step does the same for drivers).
    pub fn garbage_push_out(&mut self, k: usize) {
        let Some(c) = self.garbage_crate() else { return };
        let car = &mut self.cars[k];
        if car.y > c.pose.roof {
            return;
        }
        let t = CAR_TYPES[car.kind];
        let off = t.half_l - t.half_w;
        let mut pen = Pen::default();
        for sgn in [1.0, -1.0] {
            let cx = car.x + car.yaw.sin() * off * sgn;
            let cz = car.z + car.yaw.cos() * off * sgn;
            if !circle_obb(cx, cz, t.half_w, c.pose.x, c.pose.z, c.pose.yaw, c.pose.half_w, c.pose.half_l, Some(&mut pen)) {
                continue;
            }
            car.x += pen.x * pen.depth;
            car.z += pen.z * pen.depth;
            let vn = car.vx * pen.x + car.vz * pen.z;
            if vn < 0.0 {
                car.vx -= 1.3 * vn * pen.x;
                car.vz -= 1.3 * vn * pen.z;
            }
        }
    }

    /// Is the dumpster just in front of a car at (x, z) facing `yaw` (so AI traffic waits behind it)?
    pub fn garbage_in_the_way(&self, x: f64, z: f64, yaw: f64, half_l: f64) -> bool {
        let Some(c) = self.garbage_crate() else { return false };
        let (fx, fz) = (yaw.sin(), yaw.cos());
        let (px, pz) = (x + fx * (half_l + 2.5), z + fz * (half_l + 2.5));
        circle_obb(px, pz, 1.3, c.pose.x, c.pose.z, c.pose.yaw, c.pose.half_w, c.pose.half_l, None)
    }
}
