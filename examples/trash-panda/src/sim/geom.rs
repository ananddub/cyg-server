//! Plane geometry (port of `geom.ts`): polylines, turned rectangles, polygons, and a 32-bit hash.

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize)]
pub struct P2 {
    pub x: f64,
    pub z: f64,
}

pub const fn p2(x: f64, z: f64) -> P2 {
    P2 { x, z }
}

/// A turned rectangle: world → local is `lx = dx·c − dz·s, lz = dx·s + dz·c`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub cx: f64,
    pub cz: f64,
    pub hx: f64,
    pub hz: f64,
    pub c: f64,
    pub s: f64,
}

/// A polyline with its cumulative lengths.
#[derive(Debug, Clone, Default)]
pub struct Line {
    pub pts: Vec<P2>,
    pub cum: Vec<f64>,
    pub len: f64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LinePoint {
    pub x: f64,
    pub z: f64,
    pub dx: f64,
    pub dz: f64,
}

pub fn make_line(pts: Vec<P2>) -> Line {
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0);
    for i in 1..pts.len() {
        let d = ((pts[i].x - pts[i - 1].x).powi(2) + (pts[i].z - pts[i - 1].z).powi(2)).sqrt();
        cum.push(cum[i - 1] + d);
    }
    let len = *cum.last().unwrap_or(&0.0);
    Line { pts, cum, len }
}

/// The point at arc length `s` along the polyline (`pts`, `cum`, `len`), clamped, and the unit direction there.
pub fn line_at_raw(pts: &[P2], cum: &[f64], len: f64, mut s: f64, out: &mut LinePoint) {
    if s <= 0.0 {
        s = 0.0;
    }
    if s >= len {
        s = len;
    }
    let mut i = 1usize;
    while i < pts.len() - 1 && cum[i] < s {
        i += 1;
    }
    let a = pts[i - 1];
    let b = pts[i];
    let seg = {
        let d = cum[i] - cum[i - 1];
        if d == 0.0 { 1.0 } else { d }
    };
    let t = (s - cum[i - 1]) / seg;
    out.x = a.x + (b.x - a.x) * t;
    out.z = a.z + (b.z - a.z) * t;
    out.dx = (b.x - a.x) / seg;
    out.dz = (b.z - a.z) / seg;
}

pub fn line_at(l: &Line, s: f64, out: &mut LinePoint) {
    line_at_raw(&l.pts, &l.cum, l.len, s, out);
}

pub fn dist_point_seg(px: f64, pz: f64, ax: f64, az: f64, bx: f64, bz: f64) -> f64 {
    let dx = bx - ax;
    let dz = bz - az;
    let l2 = dx * dx + dz * dz;
    let mut t = if l2 > 0.0 { ((px - ax) * dx + (pz - az) * dz) / l2 } else { 0.0 };
    t = t.clamp(0.0, 1.0);
    let x = ax + dx * t - px;
    let z = az + dz * t - pz;
    (x * x + z * z).sqrt()
}

pub fn in_rect(r: &Rect, x: f64, z: f64, pad: f64) -> bool {
    let dx = x - r.cx;
    let dz = z - r.cz;
    let lx = dx * r.c - dz * r.s;
    let lz = dx * r.s + dz * r.c;
    lx.abs() <= r.hx + pad && lz.abs() <= r.hz + pad
}

pub fn dist_point_rect(r: &Rect, x: f64, z: f64) -> f64 {
    let dx = x - r.cx;
    let dz = z - r.cz;
    let lx = dx * r.c - dz * r.s;
    let lz = dx * r.s + dz * r.c;
    let ex = (lx.abs() - r.hx).max(0.0);
    let ez = (lz.abs() - r.hz).max(0.0);
    (ex * ex + ez * ez).sqrt()
}

pub fn rect_corners(r: &Rect) -> [P2; 4] {
    let ax = r.hx * r.c;
    let az = -r.hx * r.s;
    let bx = r.hz * r.s;
    let bz = r.hz * r.c;
    [
        p2(r.cx - ax - bx, r.cz - az - bz),
        p2(r.cx + ax - bx, r.cz + az - bz),
        p2(r.cx + ax + bx, r.cz + az + bz),
        p2(r.cx - ax + bx, r.cz - az + bz),
    ]
}

pub fn rect_bounds(r: &Rect) -> (f64, f64, f64, f64) {
    let ex = (r.hx * r.c).abs() + (r.hz * r.s).abs();
    let ez = (r.hx * r.s).abs() + (r.hz * r.c).abs();
    (r.cx - ex, r.cz - ez, r.cx + ex, r.cz + ez)
}

fn orient(p: P2, q: P2, r: P2) -> f64 {
    (q.x - p.x) * (r.z - p.z) - (q.z - p.z) * (r.x - p.x)
}

fn segs_cross(a: P2, b: P2, c: P2, d: P2) -> bool {
    let d1 = orient(c, d, a);
    let d2 = orient(c, d, b);
    let d3 = orient(a, b, c);
    let d4 = orient(a, b, d);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

pub fn dist_rect_seg(r: &Rect, a: P2, b: P2) -> f64 {
    if in_rect(r, a.x, a.z, 0.0) || in_rect(r, b.x, b.z, 0.0) {
        return 0.0;
    }
    let k = rect_corners(r);
    let mut d = dist_point_rect(r, a.x, a.z).min(dist_point_rect(r, b.x, b.z));
    for i in 0..4 {
        let p = k[i];
        let q = k[(i + 1) % 4];
        if segs_cross(p, q, a, b) {
            return 0.0;
        }
        d = d.min(dist_point_seg(p.x, p.z, a.x, a.z, b.x, b.z));
    }
    d
}

pub fn dist_rect_line(r: &Rect, l: &Line) -> f64 {
    let mut d = f64::INFINITY;
    let mut i = 1;
    while i < l.pts.len() && d > 0.0 {
        d = d.min(dist_rect_seg(r, l.pts[i - 1], l.pts[i]));
        i += 1;
    }
    d
}

pub fn rects_overlap(a: &Rect, b: &Rect, pad: f64) -> bool {
    let axes = [[a.c, -a.s], [a.s, a.c], [b.c, -b.s], [b.s, b.c]];
    for [ax, az] in axes {
        let pa = (a.hx * (a.c * ax - a.s * az)).abs() + (a.hz * (a.s * ax + a.c * az)).abs() + pad;
        let pb = (b.hx * (b.c * ax - b.s * az)).abs() + (b.hz * (b.s * ax + b.c * az)).abs() + pad;
        let d = ((b.cx - a.cx) * ax + (b.cz - a.cz) * az).abs();
        if d > pa + pb {
            return false;
        }
    }
    true
}

pub fn in_poly(poly: &[P2], x: f64, z: f64) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[j];
        if (a.z > z) != (b.z > z) && x < ((b.x - a.x) * (z - a.z)) / (b.z - a.z) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn dist_point_poly(poly: &[P2], x: f64, z: f64) -> f64 {
    let mut d = f64::INFINITY;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        d = d.min(dist_point_seg(x, z, poly[j].x, poly[j].z, poly[i].x, poly[i].z));
        j = i;
    }
    d
}

pub fn poly_area(poly: &[P2]) -> f64 {
    let mut a = 0.0;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        a += poly[j].x * poly[i].z - poly[i].x * poly[j].z;
        j = i;
    }
    a / 2.0
}

pub fn arc_points(cx: f64, cz: f64, r: f64, a0: f64, a1: f64, n: usize) -> Vec<P2> {
    (0..=n)
        .map(|i| {
            let a = a0 + ((a1 - a0) * i as f64) / n as f64;
            p2(cx + a.cos() * r, cz + a.sin() * r)
        })
        .collect()
}

/// murmur3's finaliser over a few integers: a well-mixed 32-bit hash (`hash32`).
pub fn hash32(ints: &[i32]) -> u32 {
    let mut h: i32 = 0x9e3779b9u32 as i32;
    for &v in ints {
        h = (h ^ v).wrapping_mul(0x85ebca6bu32 as i32);
        h ^= ((h as u32) >> 13) as i32;
        h = h.wrapping_mul(0xc2b2ae35u32 as i32);
        h ^= ((h as u32) >> 16) as i32;
    }
    h as u32
}

/// Snap to 1/1024 m (`q`).
pub fn q(v: f64) -> f64 {
    crate::sim::consts::js_round(v * 1024.0) / 1024.0
}
