//! Golden-vector parity against the ORIGINAL TypeScript simulation.
//!
//! `data/golden-sim.json` / `data/golden-world.json` are produced by running the untouched
//! `src/shared/*.ts` (under bun) through `tools/gen-city/gen-golden.ts`: whole-step traces of
//! scenarios (foot, ledges, wall crawl, driving, poles, run-overs, roofs, trains, bins, sewer, gulls,
//! weapons, grenades) plus probes of the pure functions (collision queries, rays, hitscan, trains,
//! fumes, outfits, hashes, lanes, sewer). Rust and V8 use different libm, so floats are compared with
//! a small tolerance (the step itself rounds to f32 at both ends, which hides ulp-level noise).

use serde_json::Value;
use smallvec::SmallVec;
use trash_panda::sim::consts::*;
use trash_panda::sim::geom::*;
use trash_panda::sim::hitscan::*;
use trash_panda::sim::outfit::*;
use trash_panda::sim::rng::mulberry32;
use trash_panda::sim::step::*;
use trash_panda::sim::town::*;
use trash_panda::sim::train::*;
use trash_panda::sim::zone::*;
use trash_panda::sim::{layout, sewer};

const SIM: &str = include_str!("../src/sim/data/golden-sim.json");
const WORLD: &str = include_str!("../src/sim/data/golden-world.json");

fn town() -> Town {
    Town::load()
}

/// JSON → f64 (`null` is the JS Infinity that JSON.stringify drops).
fn num(v: &Value) -> f64 {
    if v.is_null() { f64::INFINITY } else { v.as_f64().unwrap_or_else(|| panic!("not a number: {v}")) }
}

struct Cmp {
    max: f64,
    count: usize,
}
impl Cmp {
    fn new() -> Self {
        Cmp { max: 0.0, count: 0 }
    }
    #[track_caller]
    fn eq(&mut self, what: &str, got: f64, want: f64, tol: f64) {
        self.count += 1;
        if got == want {
            return;
        }
        if got.is_nan() || want.is_nan() {
            panic!("{what}: got {got} want {want}");
        }
        let d = (got - want).abs();
        self.max = self.max.max(d);
        assert!(d <= tol + tol * want.abs(), "{what}: got {got} want {want} (diff {d}, tol {tol})");
    }
}

// ---------------------------------------------------------------- mock world (mirrors the TS one)
struct MockWorld {
    cars: Vec<(i32, usize, f64, f64, f64, f64, f64, bool, bool)>,
    bin: i32,
    pickup: Option<(u32, i32)>,
    poles: Vec<u32>,
    npcs: Vec<(u32, f64, f64, f64)>,
    manhole: Option<(usize, bool)>,
    snatch: Option<(u32, i32)>,
}

impl MockWorld {
    fn from_json(w: &Value) -> MockWorld {
        let cars = w["cars"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| {
                        (
                            c["id"].as_i64().unwrap() as i32,
                            c["kind"].as_u64().unwrap_or(0) as usize,
                            num(&c["x"]),
                            num(&c["z"]),
                            c["yaw"].as_f64().unwrap_or(0.0),
                            c["vx"].as_f64().unwrap_or(0.0),
                            c["vz"].as_f64().unwrap_or(0.0),
                            c["driven"].as_bool().unwrap_or(false),
                            c["wreck"].as_bool().unwrap_or(false),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let pk = |v: &Value| if v.is_null() { None } else { Some((v["id"].as_u64().unwrap() as u32, v["kind"].as_i64().unwrap() as i32)) };
        MockWorld {
            cars,
            bin: w["bin"].as_i64().map_or(-1, |v| v as i32),
            pickup: pk(&w["pickup"]),
            poles: w["poles"].as_array().map(|a| a.iter().map(|v| v.as_u64().unwrap() as u32).collect()).unwrap_or_default(),
            npcs: w["npcs"]
                .as_array()
                .map(|a| a.iter().map(|n| (n["key"].as_str().unwrap().parse().unwrap(), num(&n["x"]), num(&n["y"]), num(&n["z"]))).collect())
                .unwrap_or_default(),
            manhole: if w["manhole"].is_null() { None } else { Some((w["manhole"]["i"].as_u64().unwrap() as usize, w["manhole"]["open"].as_bool().unwrap())) },
            snatch: pk(&w["snatch"]),
        }
    }
    fn seen(c: &(i32, usize, f64, f64, f64, f64, f64, bool, bool)) -> SeenCar {
        let t = &CAR_TYPES[c.1];
        SeenCar {
            pose: trash_panda::sim::train::CarPose { x: c.2, z: c.3, yaw: c.4, vx: c.5, vz: c.6, half_l: t.half_l, half_w: t.half_w, roof: t.roof },
            id: c.0,
            kind: c.1,
            driven: c.7,
            wreck: c.8,
        }
    }
}

impl WorldView for MockWorld {
    fn cars(&self, x: f64, z: f64, r: f64, f: &mut impl FnMut(&SeenCar)) {
        for c in &self.cars {
            if (c.2 - x).powi(2) + (c.3 - z).powi(2) <= r * r {
                f(&Self::seen(c));
            }
        }
    }
    fn car(&self, id: i32) -> Option<SeenCar> {
        self.cars.iter().find(|c| c.0 == id).map(Self::seen)
    }
    fn car_kind(&self, id: i32) -> usize {
        self.cars.iter().find(|c| c.0 == id).map_or(0, |c| c.1)
    }
    fn pickup(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        self.pickup.map(|(id, kind)| SeenPickup { id, kind })
    }
    fn bin(&self, _: f64, _: f64, _: f64) -> i32 {
        self.bin
    }
    fn poles(&self, _: f64, _: f64, _: f64, out: &mut SmallVec<[u32; 8]>) {
        out.extend(self.poles.iter().copied());
    }
    fn npcs(&self, _: f64, _: f64, _: f64, _: f64, out: &mut SmallVec<[SeenNpc; 8]>) {
        out.extend(self.npcs.iter().map(|n| SeenNpc { key: n.0, x: n.1, y: n.2, z: n.3 }));
    }
    fn manhole(&self, _: f64, _: f64, _: f64) -> Option<SeenManhole> {
        self.manhole.map(|(i, open)| SeenManhole { i, open })
    }
    fn snatch(&self, _: f64, _: f64, _: f64) -> Option<SeenPickup> {
        self.snatch.map(|(id, kind)| SeenPickup { id, kind })
    }
}

fn player_from(a: &[Value]) -> PlayerMotion {
    let f = |i: usize| num(&a[i]);
    let n = |i: usize| num(&a[i]) as i32;
    PlayerMotion {
        x: f(0), y: f(1), z: f(2), vx: f(3), vy: f(4), vz: f(5), yaw: f(6), mode: n(7), veh: n(8), lx: f(9), ly: f(10), lz: f(11), lyaw: f(12),
        steer: f(13), yaw_rate: f(14), grounded: f(15) != 0.0, weapon: n(16), ammo1: n(17), ammo2: n(18), ammo3: n(19), ammo4: n(20), cd: n(21),
        timer: n(22), zoomies: n(23), charge: n(24), coyote: n(25), stench: n(26),
    }
}

fn player_array(p: &PlayerMotion) -> [f64; 27] {
    [
        p.x, p.y, p.z, p.vx, p.vy, p.vz, p.yaw, f64::from(p.mode), f64::from(p.veh), p.lx, p.ly, p.lz, p.lyaw, p.steer, p.yaw_rate, f64::from(u8::from(p.grounded)),
        f64::from(p.weapon), f64::from(p.ammo1), f64::from(p.ammo2), f64::from(p.ammo3), f64::from(p.ammo4), f64::from(p.cd), f64::from(p.timer),
        f64::from(p.zoomies), f64::from(p.charge), f64::from(p.coyote), f64::from(p.stench),
    ]
}

fn input_from(v: &Value) -> InputLike {
    InputLike {
        mx: num(&v["mx"]),
        mz: num(&v["mz"]),
        throttle: num(&v["throttle"]),
        steer: num(&v["steer"]),
        aim: num(&v["aim"]),
        fire: v["fire"].as_bool().unwrap(),
        jump: v["jump"].as_bool().unwrap(),
        sprint: v["sprint"].as_bool().unwrap(),
        use_: v["use"].as_bool().unwrap(),
        weapon: v["weapon"].as_i64().unwrap() as i32,
        nade: v["nade"].as_bool().unwrap(),
        pitch: num(&v["pitch"]),
    }
}

const FIELDS: [&str; 27] = [
    "x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh", "lx", "ly", "lz", "lyaw", "steer", "yawRate", "grounded", "weapon", "ammo1", "ammo2", "ammo3", "ammo4",
    "cd", "timer", "zoomies", "charge", "coyote", "stench",
];

#[test]
fn step_player_matches_typescript_scenarios() {
    let g: Value = serde_json::from_str(SIM).unwrap();
    let town = town();
    let mut cmp = Cmp::new();
    let mut total_steps = 0usize;
    for sc in g["scenarios"].as_array().unwrap() {
        let name = sc["name"].as_str().unwrap();
        let mut p = player_from(sc["init"].as_array().unwrap());
        let time0 = num(&sc["time0"]);
        let frozen = sc["frozen"].as_bool().unwrap();
        let steps = sc["steps"].as_array().unwrap();
        let mut i = 0usize;
        let mut ev_all = 0u32;
        for seg in sc["segs"].as_array().unwrap() {
            let world = MockWorld::from_json(&seg["world"]);
            let input = input_from(&seg["input"]);
            for _ in 0..seg["n"].as_u64().unwrap() {
                let want = &steps[i];
                let mut ctx = SimCtx::new(1.0 / 30.0, time0 + i as f64 * 33.0);
                ctx.frozen = frozen;
                let ev = step_player(&town, &mut ctx, &mut p, &input, &world);
                ev_all |= ev;
                assert_eq!(ev, want["ev"].as_u64().unwrap() as u32, "{name} step {i}: event mask");
                let got = player_array(&p);
                for (k, f) in FIELDS.iter().enumerate() {
                    let w = num(&want["p"][k]);
                    if k == 7 || k == 8 || k >= 15 {
                        assert_eq!(got[k], w, "{name} step {i}: field {f}");
                    } else {
                        cmp.eq(&format!("{name} step {i}: {f}"), got[k], w, 2e-4);
                    }
                }
                // ctx outputs
                let picked = want["picked"].as_i64().map_or(-1, |v| v as i32);
                assert_eq!(ctx.picked, picked, "{name} step {i}: picked");
                assert_eq!(ctx.thrown.is_some(), !want["thrown"].is_null(), "{name} step {i}: thrown");
                if let (Some(t), Some(w)) = (ctx.thrown, want["thrown"].as_array()) {
                    for (k, v) in [t.x, t.y, t.z, t.vx, t.vy, t.vz].into_iter().enumerate() {
                        cmp.eq(&format!("{name} step {i}: thrown[{k}]"), v, num(&w[k]), 2e-4);
                    }
                }
                let wk = want["knocked"].as_array().unwrap();
                assert_eq!(ctx.knocked.len(), wk.len(), "{name} step {i}: knocked count");
                for (k, w) in ctx.knocked.iter().zip(wk) {
                    assert_eq!((k.i as i64, k.fall as i64), (w[0].as_i64().unwrap(), w[1].as_i64().unwrap()), "{name} step {i}: knocked");
                }
                let wr = want["runOver"].as_array().unwrap();
                assert_eq!(ctx.run_over.len(), wr.len(), "{name} step {i}: runOver count");
                for (r, w) in ctx.run_over.iter().zip(wr) {
                    assert_eq!(f64::from(r.key), num(&w[0]), "{name} step {i}: runOver key");
                    for (k, v) in [r.x, r.y, r.z, r.vx, r.vy, r.vz, r.at].into_iter().enumerate() {
                        cmp.eq(&format!("{name} step {i}: runOver[{k}]"), v, num(&w[k + 1]), 2e-4);
                    }
                }
                assert_eq!(ctx.hole, num(&want["hole"]) as i32, "{name} step {i}: hole");
                let wra: Vec<i64> = want["rattled"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
                let gra: Vec<i64> = ctx.rattled.iter().map(|&v| i64::from(v)).collect();
                assert_eq!(gra, wra, "{name} step {i}: rattled");
                assert_eq!(ctx.poop.is_some(), !want["poop"].is_null(), "{name} step {i}: poop");
                if let (Some(t), Some(w)) = (ctx.poop, want["poop"].as_array()) {
                    for (k, v) in [t.x, t.y, t.z, t.vx, t.vy, t.vz].into_iter().enumerate() {
                        cmp.eq(&format!("{name} step {i}: poop[{k}]"), v, num(&w[k]), 2e-4);
                    }
                }
                let sn = want["snatched"].as_i64().map_or(-1, |v| v as i32);
                assert_eq!(ctx.snatched, sn, "{name} step {i}: snatched");
                assert_eq!(ctx.dropped.is_some(), !want["dropped"].is_null(), "{name} step {i}: dropped");
                if let (Some((t, kind)), Some(w)) = (ctx.dropped, want["dropped"].as_array()) {
                    for (k, v) in [t.x, t.y, t.z, t.vx, t.vy, t.vz].into_iter().enumerate() {
                        cmp.eq(&format!("{name} step {i}: dropped[{k}]"), v, num(&w[k]), 2e-4);
                    }
                    assert_eq!(f64::from(kind), num(&w[6]));
                }
                i += 1;
                total_steps += 1;
            }
        }
        assert_eq!(ev_all, sc["evAll"].as_u64().unwrap() as u32, "{name}: all events");
    }
    println!("step_player parity: {} scenarios, {} steps, {} float compares, max abs diff {:.3e}", g["scenarios"].as_array().unwrap().len(), total_steps, cmp.count, cmp.max);
}

#[test]
fn scenarios_cover_the_required_behaviours() {
    // The TS generator asserts each of these events fired in the original; check them in the data too.
    let g: Value = serde_json::from_str(SIM).unwrap();
    let ev_of = |name: &str| -> u32 { g["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("{name}"))["evAll"].as_u64().unwrap() as u32 };
    assert!(ev_of("foot_ledge_climb") & EV_CLIMB != 0, "ledge climb");
    assert!(ev_of("zoomies_wall_crawl") & EV_WALL != 0, "wall crawl");
    assert!(ev_of("drive_crash_into_building") & EV_CRASH != 0, "crash");
    assert!(ev_of("climb_car_side") & EV_CLIMB != 0, "car side climb");
    assert!(ev_of("enter_car_from_foot") & EV_ENTER != 0, "enter car");
    assert!(ev_of("train_run_over_on_foot") & EV_TRAIN_HIT != 0, "train hit");
    assert!(ev_of("bin_hide_and_hop_out") & (EV_HIDE | EV_UNHIDE) == (EV_HIDE | EV_UNHIDE), "bins");
    assert!(ev_of("sewer_dive_scurry_climb") & (EV_SEWER | EV_UNSEWER) != 0, "sewer");
    assert!(ev_of("gull_fly_poop_snatch_drop") & (EV_POOP | EV_SNATCH | EV_DROP) == (EV_POOP | EV_SNATCH | EV_DROP), "gulls");
    assert!(ev_of("weapons_grenade_windup_throw") & EV_THROW != 0, "grenade throw");
    let knocked: usize = g["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == "drive_knock_pole").unwrap()["steps"].as_array().unwrap().iter().filter(|s| !s["knocked"].as_array().unwrap().is_empty()).count();
    assert!(knocked > 0, "poles knocked in the original");
    let ro: usize = g["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == "drive_run_over_npcs").unwrap()["steps"].as_array().unwrap().iter().filter(|s| !s["runOver"].as_array().unwrap().is_empty()).count();
    assert!(ro > 0, "run-overs in the original");
}

// ---------------------------------------------------------------- the world
#[test]
fn baked_town_matches_golden_counts_and_sewer_and_lanes() {
    let w: Value = serde_json::from_str(WORLD).unwrap();
    let town = town();
    let c = &w["counts"];
    assert_eq!(town.city.boxes.len() as u64, c["boxes"].as_u64().unwrap());
    assert_eq!(town.city.ramps.len() as u64, c["ramps"].as_u64().unwrap());
    assert_eq!(town.city.pits.len() as u64, c["pits"].as_u64().unwrap());
    assert_eq!(town.city.bins.len() as u64, c["bins"].as_u64().unwrap());
    assert_eq!(town.city.poles.len() as u64, c["poles"].as_u64().unwrap());
    assert_eq!(town.city.pickups.len() as u64, c["pickups"].as_u64().unwrap());
    // sewer: rebuilt in Rust from the baked roads, must equal the TS one
    let ms = w["manholes"].as_array().unwrap();
    assert_eq!(town.sewer.manholes.len(), ms.len(), "manhole count");
    for (i, (m, t)) in town.sewer.manholes.iter().zip(ms).enumerate() {
        assert_eq!(m.x, num(&t["x"]), "manhole {i} x");
        assert_eq!(m.z, num(&t["z"]), "manhole {i} z");
        assert_eq!(m.edge as u64, t["edge"].as_u64().unwrap(), "manhole {i} edge");
        assert_eq!(m.s, num(&t["s"]), "manhole {i} s");
        assert!((m.yaw - num(&t["yaw"])).abs() < 1e-9, "manhole {i} yaw");
    }
    let piped: Vec<bool> = w["piped"].as_array().unwrap().iter().map(|v| v.as_bool().unwrap()).collect();
    assert_eq!(town.sewer.piped, piped);
    for (i, e) in w["onEdge"].as_array().unwrap().iter().enumerate() {
        let want: Vec<u32> = e.as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
        assert_eq!(town.sewer.on_edge[i], want, "onEdge {i}");
    }
    // traffic lanes
    let lanes = w["lanes"].as_array().unwrap();
    assert_eq!(town.lanes.len(), lanes.len(), "lane count");
    let mut cmp = Cmp::new();
    for (i, (l, t)) in town.lanes.iter().zip(lanes).enumerate() {
        assert_eq!((l.edge as u64, l.fwd, l.from as u64, l.to as u64), (t["edge"].as_u64().unwrap(), t["fwd"].as_bool().unwrap(), t["from"].as_u64().unwrap(), t["to"].as_u64().unwrap()), "lane {i}");
        let next: Vec<usize> = t["next"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as usize).collect();
        assert_eq!(l.next, next, "lane {i} next");
        cmp.eq(&format!("lane {i} len"), l.line.len, num(&t["len"]), 1e-9);
        let pts = t["pts"].as_array().unwrap();
        assert_eq!(l.line.pts.len(), pts.len());
        for (a, b) in l.line.pts.iter().zip(pts) {
            cmp.eq("lane pt x", a.x, num(&b["x"]), 1e-9);
            cmp.eq("lane pt z", a.z, num(&b["z"]), 1e-9);
        }
    }
}

// ---------------------------------------------------------------- probes
fn probes() -> Value {
    serde_json::from_str::<Value>(SIM).unwrap()["probes"].take()
}

#[test]
fn static_queries_match() {
    let pr = probes();
    let town = town();
    let mut cmp = Cmp::new();
    for (i, q) in pr["queries"].as_array().unwrap().iter().enumerate() {
        let (x, z, y) = (num(&q["x"]), num(&q["z"]), num(&q["y"]));
        let mut p = XZ { x, z };
        let mut n = XZ::default();
        let mut c = Contacts::default();
        let hit = town.collide_body(&mut p, y, y, 0.35, 1.3, Some(&mut n), Some(&mut c));
        assert_eq!(hit, q["hit"].as_bool().unwrap(), "q{i} hit");
        cmp.eq("px", p.x, num(&q["px"]), 1e-9);
        cmp.eq("pz", p.z, num(&q["pz"]), 1e-9);
        cmp.eq("nx", n.x, num(&q["nx"]), 1e-9);
        cmp.eq("nz", n.z, num(&q["nz"]), 1e-9);
        assert_eq!(c.n as u64, q["contacts"].as_u64().unwrap(), "q{i} contacts");
        for (k, t) in q["ctop"].as_array().unwrap().iter().enumerate() {
            cmp.eq("ctop", c.top[k], num(t), 1e-9);
            assert_eq!(c.grab[k], q["cgrab"][k].as_bool().unwrap());
        }
        let mut car = XZ { x, z };
        let mut cn = XZ::default();
        assert_eq!(town.collide_car(&mut car, 1.0, Some(&mut cn)), q["carHit"].as_bool().unwrap(), "q{i} carHit");
        cmp.eq(&format!("q{i} cx"), car.x, num(&q["cx"]), 1e-9);
        cmp.eq(&format!("q{i} cz"), car.z, num(&q["cz"]), 1e-9);
        cmp.eq("cnx", cn.x, num(&q["cnx"]), 1e-9);
        cmp.eq("cnz", cn.z, num(&q["cnz"]), 1e-9);
        cmp.eq("ground", town.ground_height(x, z, y), num(&q["gh"]), 1e-9);
        assert_eq!(town.ceiling_above(x, z, y), num(&q["ceil"]), "q{i} ceiling");
        cmp.eq("pit", town.pit_floor(x, z), num(&q["pit"]), 1e-9);
        assert_eq!(town.inside_solid(x, z), q["inside"].as_bool().unwrap());
        assert_eq!(town.solid_at(x, y, z), q["solid"].as_bool().unwrap());
        assert_eq!(town.on_ramp(x, z), q["onRamp"].as_bool().unwrap());
        assert_eq!(i64::from(town.nearest_bin(x, y, z, 6.0)), q["bin"].as_i64().unwrap());
    }
}

#[test]
fn rays_and_hitscan_match() {
    let pr = probes();
    let town = town();
    let mut cmp = Cmp::new();
    let targets: Vec<ShotTarget> = pr["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| ShotTarget {
            x: num(&t["x"]),
            z: num(&t["z"]),
            y0: num(&t["y0"]),
            y1: num(&t["y1"]),
            y: num(&t["y"]),
            r: num(&t["r"]),
            yaw: t["yaw"].as_f64().unwrap_or(0.0),
            hw: t["hw"].as_f64(),
            hl: t["hl"].as_f64().unwrap_or(0.0),
        })
        .collect();
    let open = town.city.spawns[5];
    for (i, r) in pr["rays"].as_array().unwrap().iter().enumerate() {
        let (ox, oy, oz, yaw, pitch, range) = (num(&r["ox"]), num(&r["oy"]), num(&r["oz"]), num(&r["yaw"]), num(&r["pitch"]), num(&r["range"]));
        let d = [yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos()];
        cmp.eq(&format!("ray {i} rayStatic"), town.ray_static([ox, oy, oz], d, range), num(&r["rs"]), 1e-7);
        assert_eq!(town.segment_clear([ox, oy, oz], [ox + d[0] * 20.0, oy + d[1] * 20.0, oz + d[2] * 20.0]), r["seg"].as_bool().unwrap(), "ray {i} segmentClear");
        let mut pel = Pellet::default();
        trace_pellet(&town, open.x - 4.0 * (i % 3) as f64, 1.0, open.z, yaw, pitch * 0.2, 90.0, &targets, &mut pel);
        let w = r["pel"].as_array().unwrap();
        for (k, v) in [pel.t, pel.x, pel.y, pel.z].into_iter().enumerate() {
            cmp.eq(&format!("ray {i} pellet[{k}]"), v, num(&w[k]), 1e-7);
        }
        assert_eq!((i64::from(pel.target), i64::from(pel.bin)), (w[4].as_i64().unwrap(), w[5].as_i64().unwrap()), "ray {i} pellet hit");
        let ap = auto_pitch(&town, open.x - 4.0, 1.0, open.z, 1.5707963 + (i % 7) as f64 * 0.01 - 0.03, 60.0, &targets);
        match (ap, r["ap"].as_f64()) {
            (Some(a), Some(b)) => cmp.eq("autoPitch", a, b, 1e-9),
            (None, None) => {}
            (a, b) => panic!("ray {i} autoPitch {a:?} vs {b:?}"),
        }
        cmp.eq("raycastStatic", town.raycast_static(ox, oz, d[0], d[2], 30.0, 1.0, 2.0), num(&r["rc"]), 1e-9);
    }
    for p in pr["pellets"].as_array().unwrap() {
        let (y, pi, w, k) = (num(&p[0]), num(&p[1]), p[2].as_i64().unwrap() as i32, p[3].as_i64().unwrap() as i32);
        let (ny, np) = pellet_dir(y, pi, w, k);
        cmp.eq("pelletDir yaw", ny, num(&p[4]), 1e-12);
        cmp.eq("pelletDir pitch", np, num(&p[5]), 1e-12);
    }
    for p in pr["pelletDamage"].as_array().unwrap() {
        cmp.eq("pelletDamage", pellet_damage(p[0].as_i64().unwrap() as i32, num(&p[1])), num(&p[2]), 1e-12);
    }
    for p in pr["shotYaw"].as_array().unwrap() {
        cmp.eq("shotYaw", shot_yaw(num(&p[0]), p[1].as_i64().unwrap() as i32, p[2].as_i64().unwrap()), num(&p[3]), 1e-12);
    }
    for p in pr["shotHeight"].as_array().unwrap() {
        cmp.eq("shotHeight", shot_height(&town, num(&p[0]), num(&p[1]), num(&p[2]), p[3].as_bool().unwrap(), p[4].as_bool().unwrap()), num(&p[5]), 1e-12);
    }
    println!("rays: {} compares, max diff {:.3e}", cmp.count, cmp.max);
}

#[test]
fn grenades_drops_npcs_and_coasting_cars_match() {
    let pr = probes();
    let town = town();
    let mut cmp = Cmp::new();
    let open = town.city.spawns[5];
    for g in pr["grenades"].as_array().unwrap() {
        let p = PlayerMotion { x: open.x, y: 0.0, z: open.z, vx: 3.0, vz: 1.0, mode: g["mode"].as_i64().unwrap() as i32, ..Default::default() };
        let l = grenade_launch(&p, num(&g["aim"]), num(&g["power"]));
        for (k, v) in [l.x, l.y, l.z, l.vx, l.vy, l.vz].into_iter().enumerate() {
            cmp.eq("launch", v, num(&g["launch"][k]), 1e-12);
        }
        let mut path = GrenadePath::new();
        grenade_path(&town, &l, &mut path, GRENADE_FUSE_SUBSTEPS);
        assert_eq!(path.n as u64, g["n"].as_u64().unwrap());
        assert_eq!(path.still as u64, g["still"].as_u64().unwrap(), "still");
        let last = (path.n - 1) * 3;
        for k in 0..3 {
            cmp.eq("path last", f64::from(path.xyz[last + k]), num(&g["last"][k]), 1e-4);
            cmp.eq("path mid", f64::from(path.xyz[180 + k]), num(&g["mid"][k]), 1e-4);
        }
        let wb = g["bounces"].as_array().unwrap();
        assert_eq!(path.bounces.len(), wb.len(), "bounce count");
        for (a, b) in path.bounces.iter().zip(wb) {
            cmp.eq("bounce", *a, num(b), 1e-5);
        }
    }
    let dl = &pr["dropLanding"];
    let f = |k: usize| num(&dl["from"][k]);
    let (land, t) = drop_landing(&town, &GrenadeLike { x: f(0), y: f(1), z: f(2), vx: f(3), vy: f(4), vz: f(5) });
    for (k, v) in [land.x, land.y, land.z, t].into_iter().enumerate() {
        cmp.eq("dropLanding", v, num(&dl["to"][k]), 1e-9);
    }
    let nf = &pr["npcFlight"];
    let f = |k: usize| num(&nf["from"][k]);
    let mut nb = NpcBody { x: f(0), y: f(1), z: f(2), vx: f(3), vy: f(4), vz: f(5) };
    for (i, s) in nf["steps"].as_array().unwrap().iter().enumerate() {
        let rest = step_npc_flight(&town, &mut nb, 1.0 / 30.0);
        for (k, v) in [nb.x, nb.y, nb.z, nb.vx, nb.vy, nb.vz].into_iter().enumerate() {
            cmp.eq(&format!("npc flight {i}[{k}]"), v, num(&s[k]), 1e-9);
        }
        assert_eq!(u8::from(rest), s[6].as_u64().unwrap() as u8, "npc rest {i}");
    }
    let cs = &pr["coast"];
    let f = |k: usize| num(&cs["from"][k]);
    let mut car = CoastPose { x: f(0), y: f(1), z: f(2), vx: f(3), vz: f(4), yaw: f(5) };
    let mut body = CoastSpin { vy: f(6), yaw_rate: f(7) };
    for (i, s) in cs["steps"].as_array().unwrap().iter().enumerate() {
        coast_car(&town, &mut car, 1, &mut body, 1.0 / 30.0, None);
        for (k, v) in [car.x, car.y, car.z, car.vx, car.vz, car.yaw, body.vy, body.yaw_rate].into_iter().enumerate() {
            cmp.eq(&format!("coast {i}[{k}]"), v, num(&s[k]), 1e-9);
        }
    }
    let m = &pr["misc"];
    for (k, v) in [0.0, 5.0, 11.0, 30.0].into_iter().enumerate() {
        cmp.eq("steerLock", steer_lock(v), num(&m["steerLock"][k]), 1e-12);
    }
    cmp.eq("wheelAngle", wheel_angle(0.5, 8.0, 2.0, 0.3, 1.2), num(&m["wheel"]), 1e-12);
    assert_eq!(i64::from(pole_fall(3.0, -4.0, 0.2, 0.9)), m["poleFall"].as_i64().unwrap());
    for (k, v) in [-9.0, -3.2, 0.0, 3.2, 7.0, 100.0].into_iter().enumerate() {
        cmp.eq("wrapAngle", wrap_angle(v), num(&m["wrap"][k]), 1e-12);
    }
    println!("grenades/drops/npcs/coast: {} compares, max diff {:.3e}", cmp.count, cmp.max);
}

#[test]
fn rng_hash_outfit_and_districts_match() {
    let pr = probes();
    let mut r = mulberry32(12345);
    for (i, v) in pr["mulberry"].as_array().unwrap().iter().enumerate() {
        assert_eq!(r.next_f64(), num(v), "mulberry32[{i}]");
    }
    for h in pr["hash32"].as_array().unwrap() {
        let ints: Vec<i32> = h[0].as_array().unwrap().iter().map(|v| v.as_i64().unwrap() as i32).collect();
        assert_eq!(u64::from(hash32(&ints)), h[1].as_u64().unwrap(), "hash32 {ints:?}");
    }
    for p in pr["pickAt"].as_array().unwrap() {
        assert_eq!(layout::pick_at(7, num(&p[0]), num(&p[1]), num(&p[2]) as i32) as u64, p[3].as_u64().unwrap(), "pickAt");
    }
    let ds = layout::districts();
    for a in pr["areaAt"].as_array().unwrap() {
        let got = layout::area_at(&ds, num(&a[0]), num(&a[1])).map(|k| match k {
            layout::AreaKey::Maple => "maple",
            layout::AreaKey::OldTown => "oldtown",
            layout::AreaKey::Downtown => "downtown",
            layout::AreaKey::Plaza => "plaza",
            layout::AreaKey::Run => "run",
            layout::AreaKey::Mill => "mill",
        });
        assert_eq!(got, a[2].as_str(), "areaAt {a}");
    }
    let o = &pr["outfit"];
    let mut rr = mulberry32(777);
    for (i, want) in o["looks"].as_array().unwrap().iter().enumerate() {
        let look = random_outfit(&mut rr);
        assert_eq!(u64::from(look), want.as_u64().unwrap(), "randomOutfit {i}");
        let u = unpack_outfit(look);
        let w = &o["unpacked"][i];
        assert_eq!([u.fur, u.belly, u.head, u.face, u.neck, u.back, u.acc].map(u64::from), ["fur", "belly", "head", "face", "neck", "back", "acc"].map(|k| w[k].as_u64().unwrap()));
        assert_eq!(pack_outfit(&u), look);
    }
    for (v, want) in [0x80ffffffu32, 5, 0x80000000, 0xffffffff].into_iter().zip(o["sanitized"].as_array().unwrap()) {
        let got = sanitize_outfit(Some(v), &mut mulberry32(9));
        assert_eq!(u64::from(got), want.as_u64().unwrap(), "sanitizeOutfit {v:#x}");
    }
    let mut q = mulberry32(5);
    for want in o["names"].as_array().unwrap() {
        assert_eq!(random_name(&mut q), want.as_str().unwrap());
    }
}

#[test]
fn trains_zone_and_track_match() {
    let pr = probes();
    let town = town();
    let mut cmp = Cmp::new();
    for t in pr["trains"].as_array().unwrap() {
        let mut p = CarPose::default();
        train_car_pose(t[0].as_u64().unwrap() as usize, num(&t[1]), &mut p);
        for (k, v) in [p.x, p.z, p.yaw, p.vx, p.vz].into_iter().enumerate() {
            cmp.eq("trainCarPose", v, num(&t[k + 2]), 1e-9);
        }
    }
    for t in pr["track"].as_array().unwrap() {
        let mut p = PathPoint::default();
        track_point(num(&t[0]), &mut p);
        for (k, v) in [p.x, p.z, p.dx, p.dz].into_iter().enumerate() {
            cmp.eq("trackPoint", v, num(&t[k + 1]), 1e-9);
        }
    }
    for t in pr["trackDistance"].as_array().unwrap() {
        cmp.eq("trackDistance", track_distance(num(&t[0]), num(&t[1])), num(&t[2]), 1e-9);
    }
    for t in pr["eta"].as_array().unwrap() {
        cmp.eq("trainEta", train_eta(num(&t[0]), 5000.0, 6.0), num(&t[1]), 1e-9);
    }
    let zl = ZoneLike { x0: 0.0, z0: 0.0, r0: 185.0, x1: 20.0, z1: -30.0, r1: 115.0, shrink_at: 40000.0, done_at: 70000.0, stage: 0 };
    for z in pr["zone"].as_array().unwrap() {
        let mut s = ZoneState::default();
        zone_at(&zl, num(&z[0]), 0.0, &mut s);
        for (k, v) in [s.x, s.z, s.r, s.nx, s.nz, s.nr].into_iter().enumerate() {
            cmp.eq("zoneAt", v, num(&z[k + 1]), 1e-9);
        }
        assert_eq!(s.stage as u64, z[7].as_u64().unwrap());
        assert_eq!(s.closing, z[8].as_bool().unwrap());
        cmp.eq("zone left", s.left, num(&z[9]), 1e-9);
        cmp.eq("zone dps", s.dps, num(&z[10]), 1e-9);
        assert_eq!(s.final_, z[11].as_bool().unwrap());
    }
    let mut zr = zone_random(42);
    let (mut cx, mut cz, mut rr) = (0.0, 0.0, 185.0);
    for c in pr["nextCircle"].as_array().unwrap() {
        let rn = num(&c[0]);
        let (x, z) = next_circle(&town, &mut zr, cx, cz, rr, rn);
        cmp.eq("nextCircle x", x, num(&c[1]), 1e-9);
        cmp.eq("nextCircle z", z, num(&c[2]), 1e-9);
        (cx, cz, rr) = (x, z, rn);
    }
    for c in pr["connectors"].as_array().unwrap() {
        let (a, nx) = (c[0].as_u64().unwrap() as usize, c[1].as_u64().unwrap() as usize);
        let line = trash_panda::sim::lanes::connector(&town.lanes, a, nx);
        cmp.eq("connector len", line.len, num(&c[2]), 1e-9);
        assert_eq!(line.pts.len() as u64, c[3].as_u64().unwrap());
    }
    let _ = sewer::MANHOLE_R;
}
