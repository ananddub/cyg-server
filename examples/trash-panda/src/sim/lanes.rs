//! The traffic lanes (port of `lanes.ts`), built from the street graph.

use crate::sim::consts::LANE_OFFSET;
use crate::sim::geom::{line_at, make_line, p2, Line, LinePoint, P2};
use crate::sim::layout::{EDGE_NO_CARS, EDGE_NO_TRAFFIC};
use crate::sim::town::Roads;

#[derive(Debug, Clone)]
pub struct Lane {
    pub edge: usize,
    pub fwd: bool,
    pub from: usize,
    pub to: usize,
    pub line: Line,
    pub next: Vec<usize>,
}

/// Every lane, from `roads`.
pub fn build_lanes(roads: &Roads) -> Vec<Lane> {
    let mut lanes: Vec<Lane> = Vec::new();
    for (ei, e) in roads.edges.iter().enumerate() {
        if e.flags & (EDGE_NO_CARS | EDGE_NO_TRAFFIC) != 0 || e.half <= 0.0 {
            continue;
        }
        for fwd in [true, false] {
            let pts: Vec<P2> = if fwd { e.pts.clone() } else { e.pts.iter().rev().copied().collect() };
            let (from, to) = if fwd { (e.a, e.b) } else { (e.b, e.a) };
            let off = offset_line(&pts, LANE_OFFSET);
            let line0 = make_line(off);
            let r0 = roads.nodes[from].r;
            let r1 = roads.nodes[to].r;
            if line0.len - r0 - r1 < 2.0 {
                continue;
            }
            let t = trim(&line0, r0, line0.len - r1);
            lanes.push(Lane { edge: ei, fwd, from, to, line: make_line(t), next: Vec::new() });
        }
    }
    for li in 0..lanes.len() {
        let (to, edge) = (lanes[li].to, lanes[li].edge);
        let mut next: Vec<usize> = lanes.iter().enumerate().filter(|(_, o)| o.from == to && o.edge != edge).map(|(i, _)| i).collect();
        if next.is_empty() {
            next = lanes.iter().enumerate().filter(|(_, o)| o.from == to).map(|(i, _)| i).collect();
        }
        lanes[li].next = next;
    }
    lanes
}

/// A polyline moved `d` to its right (−dz, dx), corner points along their averaged normals.
pub fn offset_line(pts: &[P2], d: f64) -> Vec<P2> {
    let mut out = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let a = pts[i.saturating_sub(1)];
        let b = pts[(i + 1).min(pts.len() - 1)];
        let mut dx = b.x - a.x;
        let mut dz = b.z - a.z;
        let l = {
            let v = (dx * dx + dz * dz).sqrt();
            if v == 0.0 { 1.0 } else { v }
        };
        dx /= l;
        dz /= l;
        out.push(p2(pts[i].x - dz * d, pts[i].z + dx * d));
    }
    out
}

/// The part of `l` between arc lengths s0 and s1.
pub fn trim(l: &Line, s0: f64, s1: f64) -> Vec<P2> {
    let mut out = Vec::new();
    let mut p = LinePoint::default();
    line_at(l, s0, &mut p);
    out.push(p2(p.x, p.z));
    for i in 1..l.pts.len().saturating_sub(1) {
        if l.cum[i] > s0 + 0.05 && l.cum[i] < s1 - 0.05 {
            out.push(l.pts[i]);
        }
    }
    line_at(l, s1, &mut p);
    out.push(p2(p.x, p.z));
    out
}

/// The curve from the end of line `la` to the start of `lb` (a turn through a junction).
pub fn join_lines(la: &Line, lb: &Line) -> Line {
    let mut e = LinePoint::default();
    let mut s = LinePoint::default();
    line_at(la, la.len, &mut e);
    line_at(lb, 0.0, &mut s);
    let gap = ((s.x - e.x).powi(2) + (s.z - e.z).powi(2)).sqrt();
    let mut pts: Vec<P2> = Vec::new();
    if gap < 1.5 {
        pts.push(p2(e.x, e.z));
        pts.push(p2(s.x, s.z));
    } else {
        let mut k1 = (gap * 0.45).max(1.5);
        let mut k2 = k1;
        let cross = e.dx * s.dz - e.dz * s.dx;
        if cross.abs() > 0.15 {
            let wx = s.x - e.x;
            let wz = s.z - e.z;
            let t = (wx * s.dz - wz * s.dx) / cross;
            let u = (e.dx * wz - e.dz * wx) / cross;
            if t > 0.0 && u > 0.0 {
                k1 = t * 0.9;
                k2 = u * 0.9;
            }
        }
        let p1 = p2(e.x + e.dx * k1, e.z + e.dz * k1);
        let p2_ = p2(s.x - s.dx * k2, s.z - s.dz * k2);
        for i in 0..=8 {
            let t = f64::from(i) / 8.0;
            let u = 1.0 - t;
            pts.push(p2(
                u * u * u * e.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2_.x + t * t * t * s.x,
                u * u * u * e.z + 3.0 * u * u * t * p1.z + 3.0 * u * t * t * p2_.z + t * t * t * s.z,
            ));
        }
    }
    make_line(pts)
}

/// The curve from the end of lane `a` to the start of lane `b`.
pub fn connector(lanes: &[Lane], a: usize, b: usize) -> Line {
    join_lines(&lanes[a].line, &lanes[b].line)
}
