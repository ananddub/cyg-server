//! The sewer: manholes in the middle of the town's streets and the pipes under them (port of `sewer.ts`).

use crate::sim::consts::round_phase;
use crate::sim::geom::{line_at_raw, LinePoint};
use crate::sim::layout::EDGE_SPOKE;
use crate::sim::town::{RoadEdge, Town};
use crate::sim::train::track_distance;
use crate::sim::zone::ZONE_STAGES;

/// A manhole: where its cover is, which street's pipe it's on and how far along it (`s`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ManholeSpot {
    pub x: f64,
    pub z: f64,
    pub edge: usize,
    pub s: f64,
    pub yaw: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Sewer {
    pub manholes: Vec<ManholeSpot>,
    pub piped: Vec<bool>,
    pub on_edge: Vec<Vec<u32>>,
    pub at_node: Vec<Vec<u32>>,
}

/// The radius of a manhole's cover (m).
pub const MANHOLE_R: f64 = 0.45;

impl RoadEdge {
    #[inline]
    pub fn line_at(&self, s: f64, out: &mut LinePoint) {
        line_at_raw(&self.pts, &self.cum, self.len, s, out);
    }
}

/// Where the manholes go (see `buildSewer`).
pub fn build_sewer(town: &Town) -> Sewer {
    let city = &town.city;
    let nodes = &city.roads.nodes;
    let edges = &city.roads.edges;
    let piped: Vec<bool> = edges.iter().map(|e| e.flags & EDGE_SPOKE == 0).collect();
    let mut manholes: Vec<ManholeSpot> = Vec::new();
    let mut on_edge: Vec<Vec<u32>> = vec![Vec::new(); edges.len()];
    let mut at_node: Vec<Vec<u32>> = vec![Vec::new(); nodes.len()];
    for (i, e) in edges.iter().enumerate() {
        if !piped[i] {
            continue;
        }
        at_node[e.a].push(i as u32);
        at_node[e.b].push(i as u32);
    }
    let mut pt = LinePoint::default();
    for (i, e) in edges.iter().enumerate() {
        if !piped[i] {
            continue;
        }
        let s0 = nodes[e.a].r + 2.5;
        let s1 = e.len - nodes[e.b].r - 2.5;
        let room = s1 - s0;
        let at: &[f64] = if room >= 56.0 { &[0.28, 0.72] } else if room >= 3.0 { &[0.5] } else { &[] };
        for &f in at {
            let want = s0 + room * f;
            for k in 0..=24i32 {
                let s = want + (if k % 2 != 0 { 1.0 } else { -1.0 }) * f64::from((k + 1) / 2) * 0.5;
                if s < s0 || s > s1 {
                    continue;
                }
                e.line_at(s, &mut pt);
                let x = crate::sim::consts::js_round(pt.x * 100.0) / 100.0;
                let z = crate::sim::consts::js_round(pt.z * 100.0) / 100.0;
                let near = |qx: f64, qz: f64, d: f64| (qx - x).powi(2) + (qz - z).powi(2) < d * d;
                let clear = town.room_at(x, z, 0.0, 0.7)
                    && track_distance(x, z).abs() >= 9.0
                    && !city.parking.iter().any(|q| near(q.x, q.z, 3.5))
                    && !city.pickups.iter().any(|q| near(q.x, q.z, 2.5))
                    && !city.bins.iter().any(|q| near(q.x, q.z, 2.0))
                    && !city.crossings.iter().any(|q| near(q.x, q.z, 9.0))
                    && !manholes.iter().any(|q| near(q.x, q.z, 14.0));
                if !clear {
                    continue;
                }
                on_edge[i].push(manholes.len() as u32);
                manholes.push(ManholeSpot { x, z, edge: i, s: f64::from(s as f32), yaw: pt.dx.atan2(pt.dz) });
                break;
            }
        }
    }
    Sewer { manholes, piped, on_edge, at_node }
}

impl Town {
    /// The manhole whose cover (x, z) is within `reach` of, the nearest (-1: none).
    pub fn nearest_manhole(&self, x: f64, z: f64, reach: f64) -> i32 {
        let mut best = -1;
        let mut best_d = reach * reach;
        for (i, m) in self.sewer.manholes.iter().enumerate() {
            let d = (m.x - x).powi(2) + (m.z - z).powi(2);
            if d <= best_d {
                best_d = d;
                best = i as i32;
            }
        }
        best
    }

    /// Arriving at junction `n` along street `from`, heading (hx, hz): the piped street to go on along.
    pub fn next_pipe(&self, n: usize, from: usize, hx: f64, hz: f64, mx: f64, mz: f64) -> usize {
        let roads = &self.city.roads.edges;
        let stick = mx * mx + mz * mz > 0.09;
        let mut best = from;
        let mut score = f64::NEG_INFINITY;
        for &e in &self.sewer.at_node[n] {
            let e = e as usize;
            if e == from {
                continue;
            }
            let (dx, dz) = leaving(&roads[e], n);
            let sc = if stick { dx * mx + dz * mz } else { dx * hx + dz * hz };
            if sc > score {
                score = sc;
                best = e;
            }
        }
        best
    }
}

/// The sewer floods for the showdown (see `sewerFlooded`).
pub fn sewer_flooded(phase: i32, entrants: i32, alive: i32, zone_stage: usize) -> bool {
    phase == round_phase::LIVE && (zone_stage >= ZONE_STAGES.len() - 1 || (entrants > 2 && alive <= 2))
}

/// Which way street `e` leaves junction `n` (a unit vector along its first stretch from there).
pub fn leaving(e: &RoadEdge, n: usize) -> (f64, f64) {
    let from_a = e.a == n;
    let mut pt = LinePoint::default();
    e.line_at(if from_a { 0.5 } else { e.len - 0.5 }, &mut pt);
    if from_a { (pt.dx, pt.dz) } else { (-pt.dx, -pt.dz) }
}
