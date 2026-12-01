//! Trains are NOT networked: a pure function of the room clock (port of `train.ts`).
//! The predicted step evaluates them at the input's reckon stamp, the server at the very same stamp.

use crate::sim::consts::*;

pub const RAIL_HALF: f64 = 132.0;
pub const RAIL_RADIUS: f64 = 18.0;
const S: f64 = RAIL_HALF - RAIL_RADIUS;
const STRAIGHT: f64 = 2.0 * S;
const ARC: f64 = (std::f64::consts::PI / 2.0) * RAIL_RADIUS;
pub const TRACK_LENGTH: f64 = 4.0 * STRAIGHT + 4.0 * ARC;

#[derive(Debug, Clone, Copy, Default)]
pub struct PathPoint {
    pub x: f64,
    pub z: f64,
    pub dx: f64,
    pub dz: f64,
}

/// Point on the loop at distance `s` (wraps), counter-clockwise seen from above.
pub fn track_point(s: f64, out: &mut PathPoint) {
    let s = ((s % TRACK_LENGTH) + TRACK_LENGTH) % TRACK_LENGTH;
    let seg = STRAIGHT + ARC;
    let side = (s / seg).floor();
    let mut t = s - side * seg;
    let (mut x, mut z, mut dx, mut dz);
    if t < STRAIGHT {
        x = -S + t;
        z = -RAIL_HALF;
        dx = 1.0;
        dz = 0.0;
    } else {
        t -= STRAIGHT;
        let a = -std::f64::consts::FRAC_PI_2 + t / RAIL_RADIUS;
        x = S + a.cos() * RAIL_RADIUS;
        z = -S + a.sin() * RAIL_RADIUS;
        dx = -a.sin();
        dz = a.cos();
    }
    for _ in 0..(side as i32) {
        let (nx, nz) = (-z, x);
        x = nx;
        z = nz;
        let (ndx, ndz) = (-dz, dx);
        dx = ndx;
        dz = ndz;
    }
    out.x = x;
    out.z = z;
    out.dx = dx;
    out.dz = dz;
}

/// Signed distance from (x, z) to the track centre line (negative = inside the loop).
pub fn track_distance(x: f64, z: f64) -> f64 {
    let qx = x.abs() - S;
    let qz = z.abs() - S;
    let ox = qx.max(0.0);
    let oz = qz.max(0.0);
    (ox * ox + oz * oz).sqrt() + qx.max(qz).min(0.0) - RAIL_RADIUS
}

/// Track distance of the point of the loop closest to (x, z).
pub fn track_s_from_point(x: f64, z: f64) -> f64 {
    let mut best = 0.0;
    let mut best_d = f64::INFINITY;
    let mut p = PathPoint::default();
    let mut s = 0.0;
    while s < TRACK_LENGTH {
        track_point(s, &mut p);
        let d = (p.x - x).powi(2) + (p.z - z).powi(2);
        if d < best_d {
            best_d = d;
            best = s;
        }
        s += 0.5;
    }
    best
}

/// Length of each car of a train (index 0 = locomotive).
pub const CAR_LENGTHS: [f64; TRAIN_CARS] = [LOCO_LENGTH, WAGON_LENGTH, WAGON_LENGTH, WAGON_LENGTH];

/// Distance from the train's nose to each car's centre.
pub fn car_offsets() -> [f64; TRAIN_CARS] {
    let mut out = [0.0; TRAIN_CARS];
    let mut d = 0.0;
    for i in 0..TRAIN_CARS {
        out[i] = d + CAR_LENGTHS[i] / 2.0;
        d += CAR_LENGTHS[i] + TRAIN_GAP;
    }
    out
}

// (a const table: the same arithmetic as `car_offsets`, usable in hot paths without recomputing)
const fn offsets_const() -> [f64; TRAIN_CARS] {
    let mut out = [0.0; TRAIN_CARS];
    let mut d = 0.0;
    let mut i = 0;
    while i < TRAIN_CARS {
        out[i] = d + CAR_LENGTHS[i] / 2.0;
        d += CAR_LENGTHS[i] + TRAIN_GAP;
        i += 1;
    }
    out
}
pub const CAR_OFFSETS: [f64; TRAIN_CARS] = offsets_const();

pub const TRAIN_SLOTS: usize = TRAIN_COUNT * TRAIN_CARS;

#[derive(Debug, Clone, Copy)]
pub struct LocoObstacle {
    pub x: f64,
    pub z: f64,
    pub r: f64,
    pub top: f64,
}
/// What stands up through the locomotive's deck: the chimney and the steam dome.
pub const LOCO_OBSTACLES: [LocoObstacle; 2] = [
    LocoObstacle { x: 0.0, z: 2.6, r: 0.41, top: 3.625 },
    LocoObstacle { x: 0.0, z: 1.0, r: 0.32, top: 3.194 },
];

#[derive(Debug, Clone, Copy, Default)]
pub struct CarPose {
    pub x: f64,
    pub z: f64,
    pub yaw: f64,
    pub vx: f64,
    pub vz: f64,
    pub half_l: f64,
    pub half_w: f64,
    pub roof: f64,
}

/// Nose distance of train `t` at room time `time_ms`.
pub fn train_head(t: usize, time_ms: f64) -> f64 {
    (time_ms / 1000.0) * TRAIN_SPEED + (t as f64 * TRACK_LENGTH) / TRAIN_COUNT as f64
}

/// Pose of train car `slot` (train = slot / TRAIN_CARS) at room time `time_ms`.
pub fn train_car_pose(slot: usize, time_ms: f64, out: &mut CarPose) {
    let t = slot / TRAIN_CARS;
    let i = slot % TRAIN_CARS;
    let centre = train_head(t, time_ms) - CAR_OFFSETS[i];
    let bogie = CAR_LENGTHS[i] / 2.0 - 1.3;
    let mut a = PathPoint::default();
    let mut b = PathPoint::default();
    track_point(centre + bogie, &mut a);
    track_point(centre - bogie, &mut b);
    out.x = (a.x + b.x) / 2.0;
    out.z = (a.z + b.z) / 2.0;
    let fx = a.x - b.x;
    let fz = a.z - b.z;
    out.yaw = fx.atan2(fz);
    let tx = a.dx + b.dx;
    let tz = a.dz + b.dz;
    let tl = {
        let h = tx.hypot(tz);
        if h == 0.0 { 1.0 } else { h }
    };
    out.vx = (tx / tl) * TRAIN_SPEED;
    out.vz = (tz / tl) * TRAIN_SPEED;
    out.half_l = CAR_LENGTHS[i] / 2.0;
    out.half_w = TRAIN_HALF_W;
    out.roof = TRAIN_ROOF;
}

/// A rider's train coordinate U from their z in car `slot`'s frame.
pub fn train_u(slot: usize, lz_car: f64) -> f64 {
    lz_car - CAR_OFFSETS[slot % TRAIN_CARS]
}

/// Car `slot`'s local z for train coordinate U.
pub fn car_local_z(slot: usize, u: f64) -> f64 {
    u + CAR_OFFSETS[slot % TRAIN_CARS]
}

/// World x/z of a rider at (lx, U) on car `slot` at `time_ms`.
pub fn train_point_world(slot: usize, time_ms: f64, lx: f64, u: f64) -> (f64, f64) {
    let mut p = CarPose::default();
    train_car_pose(slot, time_ms, &mut p);
    let lz = car_local_z(slot, u);
    let c = p.yaw.cos();
    let s = p.yaw.sin();
    (p.x + lx * c + lz * s, p.z - lx * s + lz * c)
}

/// Is the point (x, z) over the roof of car `slot` (posed at `pose`)?
pub fn on_train_roof(slot: usize, pose: &CarPose, x: f64, z: f64) -> bool {
    let c = pose.yaw.cos();
    let s = pose.yaw.sin();
    let dx = x - pose.x;
    let dz = z - pose.z;
    let lx = dx * c - dz * s;
    let lz = dx * s + dz * c;
    if lx.abs() > pose.half_w + TRAIN_EDGE {
        return false;
    }
    let i = slot % TRAIN_CARS;
    let coupled = if lz > 0.0 { i > 0 } else { i < TRAIN_CARS - 1 };
    lz.abs() <= pose.half_l + if coupled { TRAIN_BRIDGE } else { TRAIN_EDGE }
}

/// Seconds until a train next covers track distance `s` (0 while one is on it).
pub fn train_eta(s: f64, time_ms: f64, margin: f64) -> f64 {
    let mut best = f64::INFINITY;
    let train_len = CAR_OFFSETS[TRAIN_CARS - 1] + CAR_LENGTHS[TRAIN_CARS - 1] / 2.0;
    for t in 0..TRAIN_COUNT {
        let mut d = (train_head(t, time_ms) - (s - margin)) % TRACK_LENGTH;
        if d < 0.0 {
            d += TRACK_LENGTH;
        }
        if d <= train_len + margin * 2.0 {
            return 0.0;
        }
        best = best.min((TRACK_LENGTH - d) / TRAIN_SPEED);
    }
    best
}

/// Largest correction (ms) one input's reckon stamp takes towards its measured time.
pub const STAMP_SLEW_MS: f64 = 1.0;
/// A measured time further than this (ms) from the running stamp is a clock jump, not jitter: resync.
pub const STAMP_RESYNC_MS: f64 = 150.0;

/// The reckon stamp of the next input of one player: `prev` (the last stamp, `None` for the first)
/// plus one tick, nudged at most `STAMP_SLEW_MS` towards `measured` (when the input arrived / was issued).
///
/// Trains move 11 m/s, so stamping each input with its raw arrival time puts the train a few
/// decimetres off per ms of network jitter, differently on the client and the server — a rider or
/// a raccoon pressed against a car then gets shoved back and forth by every correction. A stamp that
/// advances one even tick per input is jitter-free on both sides (the client runs the same filter on
/// its own issue time), and still follows the real clock.
pub fn smooth_stamp(prev: Option<f64>, measured: f64) -> f64 {
    let Some(prev) = prev else { return measured.floor() };
    let expected = prev + 1000.0 / TICK_RATE;
    let diff = measured - expected;
    if diff.abs() > STAMP_RESYNC_MS {
        return measured.floor();
    }
    (expected + diff.clamp(-STAMP_SLEW_MS, STAMP_SLEW_MS)).floor()
}

#[cfg(test)]
mod stamp_tests {
    use super::*;

    #[test]
    fn jitter_free_and_even() {
        // arrivals jittering ±12 ms around a 33.3 ms cadence: stamps advance ~33 ms each, never back
        let mut prev = None;
        let mut last = 0.0;
        for n in 0..300 {
            let j = ((n * 7919) % 25) as f64 - 12.0;
            let s = smooth_stamp(prev, 10_000.0 + n as f64 * 1000.0 / TICK_RATE + j);
            if n > 0 {
                let d = s - last;
                assert!((32.0..=35.0).contains(&d), "step {d}");
            }
            last = s;
            prev = Some(s);
        }
    }

    #[test]
    fn follows_clock_and_resyncs() {
        let mut prev = Some(1000.0);
        // a persistent 5 ms offset is closed within a few steps
        for n in 1..40 {
            prev = Some(smooth_stamp(prev, 1005.0 + n as f64 * 1000.0 / TICK_RATE));
        }
        assert!((prev.unwrap() - (1005.0 + 39.0 * 1000.0 / TICK_RATE)).abs() <= 1.0);
        assert_eq!(smooth_stamp(prev, 90_000.4), 90_000.0);
    }
}
