// Runs the ORIGINAL TypeScript simulation through a battery of scenarios and function probes and
// dumps the traces as golden vectors for the Rust parity tests (sim/tests/golden.rs).
//   bun gen-golden.ts <path to trash-panda-royale/src/shared> <out dir>
import { writeFileSync } from "node:fs";
const [src, out] = process.argv.slice(2);
if (!src || !out) throw new Error("usage: bun gen-golden.ts <src/shared> <out dir>");
const sim: any = await import(`${src}/sim.ts`);
const map: any = await import(`${src}/map.ts`);
const K: any = await import(`${src}/constants.ts`);
const T: any = await import(`${src}/train.ts`);
const H: any = await import(`${src}/hitscan.ts`);
const Z: any = await import(`${src}/zone.ts`);
const O: any = await import(`${src}/outfit.ts`);
const G: any = await import(`${src}/geom.ts`);
const D: any = await import(`${src}/districts.ts`);
const SW: any = await import(`${src}/sewer.ts`);
const L: any = await import(`${src}/lanes.ts`);
const CITY = map.CITY;

const FIELDS = ["x","y","z","vx","vy","vz","yaw","mode","veh","lx","ly","lz","lyaw","steer","yawRate","grounded","weapon","ammo1","ammo2","ammo3","ammo4","cd","timer","zoomies","charge","coyote","stench"];
const snap = (p: any) => FIELDS.map((f) => (typeof p[f] === "boolean" ? (p[f] ? 1 : 0) : p[f]));
const newPlayer = (o: any = {}) => ({
  x: 0, y: 0, z: 0, vx: 0, vy: 0, vz: 0, yaw: 0, mode: 0, veh: -1, lx: 0, ly: 0, lz: 0, lyaw: 0, steer: 0, yawRate: 0,
  grounded: true, weapon: 0, ammo1: 0, ammo2: 0, ammo3: 0, ammo4: 0, cd: 0, timer: 0, zoomies: 0, charge: 0, coyote: 0, stench: 0, ...o,
});
const inp = (o: any = {}) => ({ mx: 0, mz: 0, throttle: 0, steer: 0, aim: 0, fire: false, jump: false, sprint: false, use: false, weapon: 0, nade: false, pitch: 0, ...o });

function carOf(c: any) {
  const t = K.CAR_TYPES[c.kind ?? 0];
  return { id: c.id, kind: c.kind ?? 0, x: c.x, z: c.z, yaw: c.yaw ?? 0, vx: c.vx ?? 0, vz: c.vz ?? 0, halfL: t.halfL, halfW: t.halfW, roof: t.roof, driven: !!c.driven, wreck: !!c.wreck };
}
function mkWorld(w: any = {}) {
  const cars = (w.cars ?? []).map(carOf);
  return {
    cars: (x: number, z: number, r: number) => cars.filter((c: any) => (c.x - x) ** 2 + (c.z - z) ** 2 <= r * r),
    car: (id: number) => cars.find((c: any) => c.id === id) ?? null,
    carKind: (id: number) => cars.find((c: any) => c.id === id)?.kind ?? 0,
    pickup: () => w.pickup ?? null,
    bin: () => w.bin ?? -1,
    poles: () => w.poles ?? [],
    npcs: () => w.npcs ?? [],
    manhole: () => w.manhole ?? null,
    snatch: () => w.snatch ?? null,
  };
}

const scenarios: any[] = [];
function run(name: string, init: any, segs: any[], opts: any = {}) {
  const p: any = newPlayer(init);
  const steps: any[] = [];
  const evAll = { v: 0 };
  let i = 0;
  const world0 = opts.world ?? {};
  const outSegs: any[] = [];
  for (const seg of segs) {
    const w = mkWorld(seg.world ?? world0);
    outSegs.push({ n: seg.n, input: inp(seg.input), world: seg.world ?? world0 });
    for (let k = 0; k < seg.n; k++, i++) {
      const ctx: any = { dt: 1 / 30, time: (opts.time0 ?? 10000) + i * 33, frozen: !!opts.frozen, memo: (_: string, c: any) => c() };
      const ev = sim.stepPlayer(ctx, p, inp(seg.input), w);
      evAll.v |= ev;
      steps.push({
        ev, p: snap(p), picked: ctx.picked || "", thrown: ctx.thrown ? [ctx.thrown.x, ctx.thrown.y, ctx.thrown.z, ctx.thrown.vx, ctx.thrown.vy, ctx.thrown.vz] : null,
        knocked: (ctx.knocked ?? []).map((q: any) => [q.i, q.fall]), runOver: (ctx.runOver ?? []).map((q: any) => [Number(q.key), q.x, q.y, q.z, q.vx, q.vy, q.vz, q.at]),
        hole: ctx.hole, rattled: ctx.rattled ?? [], poop: ctx.poop ? [ctx.poop.x, ctx.poop.y, ctx.poop.z, ctx.poop.vx, ctx.poop.vy, ctx.poop.vz] : null,
        snatched: ctx.snatched || "", dropped: ctx.dropped ? [ctx.dropped.x, ctx.dropped.y, ctx.dropped.z, ctx.dropped.vx, ctx.dropped.vy, ctx.dropped.vz, ctx.dropped.kind] : null,
      });
    }
  }
  if (opts.expect !== undefined && (evAll.v & opts.expect) !== opts.expect) {
    throw new Error(`scenario ${name}: expected events ${opts.expect} but TS produced ${evAll.v}`);
  }
  scenarios.push({ name, init: snap(newPlayer(init)), segs: outSegs, time0: opts.time0 ?? 10000, frozen: !!opts.frozen, evAll: evAll.v, steps });
}

const open = CITY.spawns[5];
const open2 = CITY.spawns[40];
// a plain low wall-like box: axis aligned, grabbable, 0.8..1.6 high
const lowBox = CITY.boxes.find((b: any) => !b.rot && b.base === undefined && b.pole === undefined && b.loose === undefined && b.grab !== false && b.top >= 0.9 && b.top <= 1.5 && b.maxX - b.minX >= 1.5 && b.maxZ - b.minZ >= 1.5);
const tallBox = CITY.boxes.find((b: any) => !b.rot && b.base === undefined && b.top >= 6 && b.maxX - b.minX >= 8 && b.maxZ - b.minZ >= 8 && b.grab !== false && b.maxX < 100 && b.minX > -100);

run("foot_walk_jump_aim", { x: open.x, z: open.z }, [
  { n: 12, input: { mx: 100 } }, { n: 15, input: { mx: 70, mz: 70, sprint: true } }, { n: 3, input: { mx: 70, mz: 70, sprint: true, jump: true } },
  { n: 25, input: { mz: -100, aim: 1.2 } }, { n: 10, input: { aim: -2.0, fire: true } }, { n: 20, input: {} },
], { expect: K.Mode ? sim.EV_JUMP : 0 });
if (lowBox) {
  const cx = (lowBox.minX + lowBox.maxX) / 2, cz = (lowBox.minZ + lowBox.maxZ) / 2;
  run("foot_ledge_climb", { x: lowBox.minX - 1.6, z: cz }, [{ n: 6, input: { mx: 100, sprint: true } }, { n: 8, input: { mx: 100, sprint: true, jump: true } }, { n: 30, input: { mx: 100 } }, { n: 10, input: {} }], { expect: sim.EV_JUMP | sim.EV_CLIMB });
}
if (tallBox) {
  const cz = (tallBox.minZ + tallBox.maxZ) / 2;
  run("zoomies_wall_crawl", { x: tallBox.minX - 5, z: cz, zoomies: 450 }, [
    { n: 25, input: { mx: 100, sprint: true } }, { n: 40, input: { mx: 100 } }, { n: 25, input: { mx: 100, mz: -60 } }, { n: 20, input: { mx: -100 } }, { n: 15, input: { mx: 100, jump: true } }, { n: 20, input: {} },
  ], { expect: sim.EV_WALL });
  run("zoomies_wall_top_and_fall", { x: tallBox.minX - 5, z: cz, zoomies: 90 }, [{ n: 20, input: { mx: 100, sprint: true } }, { n: 80, input: { mx: 100 } }, { n: 40, input: {} }], { expect: sim.EV_WALL });
}
run("fall_daze", { x: open.x, z: open.z, y: 14, grounded: false }, [{ n: 60, input: {} }], { expect: sim.EV_DAZE });
run("ragdoll_knocked", { x: open2.x, z: open2.z, mode: 4, timer: 20, vx: 12, vz: -6, vy: 8, grounded: false }, [{ n: 80, input: { mx: 100 } }]);
run("dead_body", { x: open2.x, z: open2.z, mode: 5, vx: 6, grounded: true }, [{ n: 20, input: {} }]);
run("frozen_round", { x: open.x, z: open.z, weapon: 1, ammo1: 10 }, [{ n: 20, input: { mx: 100, aim: 0.7, fire: true, jump: true } }], { frozen: true });

// ---- weapons
run("weapons_pistol_smg_shotgun", { x: open.x, z: open.z, weapon: 1, ammo1: 10, ammo2: 30, ammo3: 5 }, [
  { n: 20, input: { fire: true, weapon: 1, aim: 0.3 } }, { n: 15, input: { fire: true, weapon: 2, aim: 0.3 } }, { n: 6, input: { fire: true, weapon: 3, aim: 1.0, pitch: -3000 } },
  { n: 40, input: { weapon: 0 } }, { n: 10, input: { fire: true, weapon: 0 } },
], { expect: sim.EV_FIRE });
run("weapons_shotgun_air_kick", { x: open.x, z: open.z, y: 3, grounded: false, weapon: 3, ammo3: 5 }, [{ n: 4, input: { fire: true, aim: 0.5, pitch: -6000, weapon: 3 } }, { n: 40, input: {} }], { expect: sim.EV_FIRE });
run("weapons_grenade_windup_throw", { x: open.x, z: open.z, weapon: 4, ammo4: 3 }, [{ n: 22, input: { nade: true, aim: 0.8 } }, { n: 6, input: { aim: 0.8 } }, { n: 40, input: { fire: true, weapon: 4, aim: -1 } }, { n: 40, input: { weapon: 4, aim: -1 } }], { expect: sim.EV_THROW });
run("pickup_weapon_and_coffee", { x: open.x, z: open.z }, [{ n: 1, input: {}, world: { pickup: { id: 3, kind: 3 } } }, { n: 5, input: { mx: 100 } }, { n: 1, input: {}, world: { pickup: { id: 9, kind: 6 } } }, { n: 40, input: { mx: 100, sprint: true } }, { n: 30, input: { mx: 50 } }], { expect: sim.EV_PICKUP });

// ---- cars
const car7 = (o: any = {}) => ({ id: 7, kind: 0, x: open.x, z: open.z, yaw: 0, driven: true, ...o });
run("drive_accel_steer_brake_reverse", { x: open.x, z: open.z, mode: 1, veh: 7, yaw: 0, y: 0 }, [
  { n: 50, input: { throttle: 100 } }, { n: 40, input: { throttle: 100, steer: -80 } }, { n: 30, input: { throttle: 100, steer: 80, jump: true } },
  { n: 25, input: { throttle: -100 } }, { n: 30, input: { throttle: -100 } }, { n: 30, input: { throttle: 100, steer: 100 } }, { n: 20, input: {} },
], { world: { cars: [car7()] } });
run("drive_taxi_and_van", { x: open2.x, z: open2.z, mode: 1, veh: 7, yaw: 1.2 }, [{ n: 70, input: { throttle: 100, steer: 40 } }, { n: 30, input: { throttle: -100 } }], { world: { cars: [car7({ kind: 3, x: open2.x, z: open2.z })] } });
if (tallBox) {
  const cz = (tallBox.minZ + tallBox.maxZ) / 2;
  run("drive_crash_into_building", { x: tallBox.minX - 14, z: cz, mode: 1, veh: 7, yaw: Math.PI / 2 }, [{ n: 80, input: { throttle: 100 } }, { n: 20, input: { throttle: -100 } }], { expect: sim.EV_CRASH, world: { cars: [car7({ x: tallBox.minX - 14, z: cz, yaw: Math.PI / 2 })] } });
}
run("drive_other_car_and_exit", { x: open.x, z: open.z, mode: 1, veh: 7, yaw: 0 }, [{ n: 40, input: { throttle: 100 } }, { n: 1, input: { use: true } }, { n: 10, input: {} }], { expect: sim.EV_EXIT, world: { cars: [car7(), { id: 8, kind: 1, x: open.x, z: open.z + 12, yaw: 0, driven: false }] } });
const pole = CITY.poles[10];
run("drive_knock_pole", { x: pole.x - 12, z: pole.z, mode: 1, veh: 7, yaw: Math.PI / 2, vx: 14, vz: 0, y: 0 }, [{ n: 40, input: { throttle: 100 } }], { expect: 0, world: { cars: [car7({ x: pole.x - 12, z: pole.z, yaw: Math.PI / 2 })], poles: [10] } });
run("drive_run_over_npcs", { x: open.x, z: open.z, mode: 1, veh: 7, yaw: 0, vz: 12 }, [{ n: 40, input: { throttle: 100 } }], { world: { cars: [car7()], npcs: [{ key: "1", x: open.x, y: 0, z: open.z + 6 }, { key: "2", x: open.x + 0.3, y: 0, z: open.z + 9 }] } });
run("enter_car_from_foot", { x: open.x + 1.9, z: open.z }, [{ n: 5, input: {} }, { n: 1, input: { use: true } }, { n: 20, input: { throttle: 100 } }], { expect: sim.EV_ENTER, world: { cars: [car7({ driven: false })] } });
run("car_roof_ride_and_dismount", { x: open.x, z: open.z, y: 1.45, mode: 2, veh: 7, lx: 0, ly: 1.45, lz: 0, lyaw: 0 }, [{ n: 20, input: { mz: 100 } }, { n: 10, input: { jump: true } }, { n: 40, input: { mx: 100 } }, { n: 10, input: {} }], { world: { cars: [car7({ driven: false })] } });
run("climb_car_side", { x: open.x - 2.0, z: open.z, y: 0.5, grounded: false, vy: 4 }, [{ n: 8, input: { mx: 100 } }, { n: 30, input: {} }], { expect: 0, world: { cars: [car7({ driven: false })] } });
run("jump_onto_car_roof", { x: open.x - 1.5, z: open.z + 0.3, y: 2.6, grounded: false, vy: -1 }, [{ n: 25, input: { mx: 30 } }], { world: { cars: [car7({ driven: false })] } });

// ---- trains
const tr = (slot: number, ms: number) => { const o: any = { x: 0, z: 0, yaw: 0, vx: 0, vz: 0, halfL: 0, halfW: 0, roof: 0 }; return T.trainCarPose(slot, ms, o); };
{
  const t0 = 10000;
  const c1 = tr(1, t0);
  run("train_ride_walk_cross_couplings", { x: c1.x, z: c1.z, y: 3, mode: 3, veh: 1, lx: 0, ly: 3, lz: T.trainU(1, 0), lyaw: 0 }, [{ n: 60, input: { mz: 100 } }, { n: 60, input: { mz: -100, sprint: true } }, { n: 15, input: { jump: true, mz: 100 } }, { n: 20, input: { mx: 100 } }, { n: 20, input: {} }], { time0: t0 });
  run("train_use_dismount", { x: c1.x, z: c1.z, y: 3, mode: 3, veh: 1, lx: 0.5, ly: 3, lz: T.trainU(1, 0), lyaw: 0 }, [{ n: 10, input: {} }, { n: 1, input: { use: true } }, { n: 20, input: {} }], { time0: t0, expect: sim.EV_EXIT === undefined ? 0 : sim.EV_FALL_OFF });
  // stand on the track where the first train's nose will be in 2 s
  const head = T.trainHead(0, t0 + 2000), pp: any = { x: 0, z: 0, dx: 0, dz: 0 };
  T.trackPoint(head + 6, pp);
  run("train_run_over_on_foot", { x: pp.x + pp.dz * 0, z: pp.z, yaw: 0 }, [{ n: 90, input: {} }], { time0: t0, expect: sim.EV_TRAIN_HIT });
  run("train_drive_hit", { x: pp.x, z: pp.z, mode: 1, veh: 7, yaw: Math.atan2(pp.dx, pp.dz), vx: pp.dx * 5, vz: pp.dz * 5 }, [{ n: 90, input: { throttle: 30 } }], { time0: t0, world: { cars: [car7({ x: pp.x, z: pp.z, yaw: Math.atan2(pp.dx, pp.dz) })] } });
  // jump into a train's side next to the tracks
  const c2 = tr(2, t0 + 0), nx = Math.cos(c2.yaw), nz = -Math.sin(c2.yaw);
  run("train_climb_side", { x: c2.x + nx * 3.4, z: c2.z + nz * 3.4, y: 0.4, vy: 5, grounded: false, vx: c2.vx, vz: c2.vz }, [{ n: 12, input: { mx: Math.round(-nx * 100), mz: Math.round(-nz * 100) } }, { n: 30, input: {} }], { time0: t0 });
}

// ---- bins
{
  const b = CITY.bins[3];
  run("bin_hide_and_hop_out", { x: b.x + 0.4, z: b.z, y: b.y }, [{ n: 3, input: {} }, { n: 1, input: { use: true }, world: { bin: 3 } }, { n: 15, input: { aim: 2.0 }, world: { bin: 3 } }, { n: 1, input: { fire: true, aim: 2.0, mx: 100 }, world: { bin: 3 } }, { n: 25, input: {} }], { expect: sim.EV_HIDE | sim.EV_UNHIDE, world: { bin: 3 } });
  run("bin_stale_index", { x: b.x, z: b.z, y: b.y, mode: 6, veh: 9999 }, [{ n: 3, input: {} }]);
}

// ---- sewer
{
  const ms = SW.MANHOLES;
  const m = ms[4], e = CITY.roads.edges[m.edge];
  const pt: any = { x: 0, z: 0, dx: 0, dz: 0 };
  require("node:assert");
  const lineAt = (await import(`${src}/geom.ts`)).lineAt;
  lineAt(e, m.s, pt);
  const mx = Math.round(pt.dx * 100), mz = Math.round(pt.dz * 100);
  run("sewer_dive_scurry_climb", { x: m.x + 0.3, z: m.z, y: 0 }, [
    { n: 2, input: {} }, { n: 1, input: { use: true }, world: { manhole: { i: 4, open: false } } }, { n: 12, input: {} }, { n: 60, input: { mx, mz } }, { n: 40, input: { mx: -mx, mz: -mz } }, { n: 30, input: {} }, { n: 1, input: { use: true } }, { n: 40, input: { mx: 100 } },
  ], { expect: sim.EV_SEWER, world: { manhole: { i: 4, open: false } } });
  run("sewer_fall_in_open_lid_and_gasp", { x: m.x, z: m.z, y: 0 }, [{ n: 1, input: {}, world: { manhole: { i: 4, open: true } } }, { n: 20, input: { mx, mz } }, { n: 500, input: { mx, mz } }, { n: 40, input: {} }], { expect: sim.EV_SEWER });
  run("sewer_lost_state", { x: 0, z: 0, mode: 8, veh: 9999, lz: 3.5 }, [{ n: 3, input: {} }]);
  // a long scurry along a junction-rich pipe with the stick steering
  const m2 = ms[10];
  run("sewer_junction_steering", { x: m2.x, z: m2.z, y: 0 }, [{ n: 1, input: { use: true }, world: { manhole: { i: 10, open: false } } }, { n: 10, input: {} }, { n: 200, input: { mx: 100 } }, { n: 200, input: { mz: -100 } }, { n: 200, input: { mx: -100, mz: 100 } }], { world: { manhole: { i: 10, open: false } } });
}

// ---- gull
run("gull_fly_poop_snatch_drop", { x: open.x, z: open.z, y: 12, mode: 9, veh: -1, grounded: false }, [
  { n: 40, input: { mx: 100, jump: true } }, { n: 40, input: { mz: -100, sprint: true, aim: 0.4 } }, { n: 5, input: { fire: true } }, { n: 20, input: {} },
  { n: 2, input: { use: true }, world: { snatch: { id: 4, kind: 3 } } }, { n: 2, input: { use: true } }, { n: 30, input: { mx: -100 } },
], { expect: sim.EV_POOP | sim.EV_SNATCH | sim.EV_DROP });
run("gull_shooed_tumble", { x: open.x, z: open.z, y: 8, mode: 9, grounded: false, timer: 36, vx: 5 }, [{ n: 60, input: { mx: 100 } }]);
if (tallBox) {
  const cz = (tallBox.minZ + tallBox.maxZ) / 2;
  run("gull_into_building", { x: tallBox.minX - 10, z: cz, y: 3, mode: 9, grounded: false }, [{ n: 80, input: { mx: 100 } }]);
}

// ---- function probes
const probes: any = {};
// grenade flights
{
  const gl: any[] = [];
  for (const [aim, power, mode] of [[0, 0, 0], [0.8, 0.5, 0], [-2, 1, 0], [1, 1, 1]] as const) {
    const p: any = newPlayer({ x: open.x, y: 0, z: open.z, vx: 3, vz: 1, mode });
    const g = sim.grenadeLaunch(p, aim, power);
    const path = sim.grenadePath(g);
    gl.push({ aim, power, mode, launch: [g.x, g.y, g.z, g.vx, g.vy, g.vz], n: path.n, still: path.still, bounces: path.bounces, last: [path.xyz[(path.n - 1) * 3], path.xyz[(path.n - 1) * 3 + 1], path.xyz[(path.n - 1) * 3 + 2]], mid: [path.xyz[60 * 3], path.xyz[60 * 3 + 1], path.xyz[60 * 3 + 2]] });
  }
  probes.grenades = gl;
  const d: any = { x: open.x, y: 9, z: open.z, vx: 2, vy: 1, vz: 0 };
  const land = sim.dropLanding(d);
  probes.dropLanding = { from: [d.x, d.y, d.z, d.vx, d.vy, d.vz], to: [land.x, land.y, land.z, land.t] };
  const nb: any = { x: open.x, y: 5, z: open.z, vx: 6, vy: 8, vz: 2 };
  const nbs: any[] = [];
  for (let i = 0; i < 60; i++) { const rest = sim.stepNpcFlight(nb, 1 / 30); nbs.push([nb.x, nb.y, nb.z, nb.vx, nb.vy, nb.vz, rest ? 1 : 0]); }
  probes.npcFlight = { from: [open.x, 5, open.z, 6, 8, 2], steps: nbs };
  const car: any = { x: open.x, y: 0, z: open.z, vx: 10, vz: 4, yaw: 0.7 }, body: any = { vy: 0, yawRate: 1.2 };
  const cs: any[] = [];
  for (let i = 0; i < 60; i++) { sim.coastCar(car, 1, body, 1 / 30); cs.push([car.x, car.y, car.z, car.vx, car.vz, car.yaw, body.vy, body.yawRate]); }
  probes.coast = { from: [open.x, 0, open.z, 10, 4, 0.7, 0, 1.2], steps: cs };
  probes.misc = { carLights: [], steerLock: [0, 5, 11, 30].map((v) => sim.steerLock(v)), wheel: sim.wheelAngle(0.5, 8, 2, 0.3, 1.2), poleFall: sim.poleFall(3, -4, 0.2, 0.9), wrap: [-9, -3.2, 0, 3.2, 7, 100].map(sim.wrapAngle) };
}
// seeded random
{
  const r = map.mulberry32(12345);
  probes.mulberry = Array.from({ length: 16 }, () => r());
  probes.hash32 = [[1], [1, 2], [-5, 99, 1234567], [0x7fffffff, -2147483648]].map((a) => [a, G.hash32(...a)]);
  probes.pickAt = [[0, 0, 0], [12.3, -45.6, 1], [-100, 99.9, 7]].map(([x, z, s]) => [x, z, s, D.pickAt([0,1,2,3,4,5,6], x, z, s)]);
  const ar = [[0, 0], [-80, -80], [60, -60], [-60, 60], [80, 80], [-30, -50], [200, 0], [-65, -35], [-65, -60]].map(([x, z]) => [x, z, D.areaAt(x, z)]);
  probes.areaAt = ar;
}
// outfits
{
  const r = map.mulberry32(777);
  const looks = Array.from({ length: 24 }, () => O.randomOutfit(r));
  probes.outfit = { looks, unpacked: looks.map((l: number) => O.unpackOutfit(l)), sanitized: [0x80ffffff, 5, 0x80000000, 0xffffffff].map((v) => O.sanitizeOutfit(v, map.mulberry32(9))), names: (() => { const q = map.mulberry32(5); return Array.from({ length: 6 }, () => O.randomName(q)); })() };
}
// trains, zone
{
  probes.trains = [0, 1234, 55555, 123456].flatMap((t) => [0, 1, 3, 4, 7].map((slot) => { const p = tr(slot, t); return [slot, t, p.x, p.z, p.yaw, p.vx, p.vz]; }));
  probes.track = [0, 33.3, 250, 500, 700, 1000].map((s) => { const o: any = { x: 0, z: 0, dx: 0, dz: 0 }; T.trackPoint(s, o); return [s, o.x, o.z, o.dx, o.dz]; });
  probes.trackDistance = [[0, 0], [100, 130], [140, -30], [132, 132]].map(([x, z]) => [x, z, T.trackDistance(x, z)]);
  probes.eta = [0, 100, 500].map((s) => [s, T.trainEta(s, 5000)]);
  const zl = { x0: 0, z0: 0, r0: 185, x1: 20, z1: -30, r1: 115, shrinkAt: 40000, doneAt: 70000, stage: 0 };
  probes.zone = [0, 30000, 40000, 55000, 70000, 99999].map((t) => { const o = Z.newZoneState(); Z.zoneAt(zl, t, 0, o); return [t, o.x, o.z, o.r, o.nx, o.nz, o.nr, o.stage, o.closing, o.left, o.dps, o.final]; });
  const zr = Z.zoneRandom(42), nc: any[] = [];
  let cx = 0, cz = 0, rr = 185;
  for (const rn of [115, 70, 40, 20, 8, 0]) { const o: any = { x: 0, z: 0 }; Z.nextCircle(zr, cx, cz, rr, rn, o); nc.push([rn, o.x, o.z]); cx = o.x; cz = o.z; rr = rn; }
  probes.nextCircle = nc;
}
// static-world queries on a grid, rays, hitscan
{
  const q: any[] = [], rnd = map.mulberry32(2024);
  for (let i = 0; i < 400; i++) {
    const x = (rnd() * 2 - 1) * 150, z = (rnd() * 2 - 1) * 150, y = [0, 0.3, 1.5, 4, 8][i % 5];
    const p = { x, z };
    const n = { x: 0, z: 0 };
    const c = map.newContacts();
    const hit = map.collideBody(p, y, y, 0.35, 1.3, n, c);
    const car = { x, z }, cn = { x: 0, z: 0 };
    const carHit = map.collideCar(car, 1.0, cn);
    q.push({ x, z, y, hit, px: p.x, pz: p.z, nx: n.x, nz: n.z, contacts: c.n, ctop: c.top.slice(0, c.n), cgrab: c.grab.slice(0, c.n), carHit, cx: car.x, cz: car.z, cnx: cn.x, cnz: cn.z, gh: map.groundHeight(x, z, y), ceil: map.ceilingAbove(x, z, y), pit: map.pitFloor(x, z), inside: map.insideSolid(x, z), solid: map.solidAt(x, y, z), onRamp: map.onRamp(x, z), bin: map.nearestBin(x, y, z, 6) });
  }
  probes.queries = q;
  const rays: any[] = [];
  const targets = [{ x: open.x + 8, z: open.z, y0: 0, y1: 1.45, y: 0.8, r: 0.5 }, { x: open.x, z: open.z + 12, y0: 0, y1: 1.5, y: 0.7, r: 1, yaw: 0.4, hw: 1, hl: 2 }];
  for (let i = 0; i < 300; i++) {
    const ox = (rnd() * 2 - 1) * 140, oz = (rnd() * 2 - 1) * 140, oy = rnd() * 6, yaw = rnd() * 6.28 - 3.14, pitch = (rnd() - 0.5) * 1.2, range = [18, 90][i % 2];
    const dx = Math.sin(yaw) * Math.cos(pitch), dy = Math.sin(pitch), dz = Math.cos(yaw) * Math.cos(pitch);
    const rs = map.rayStatic(ox, oy, oz, dx, dy, dz, range);
    const pel = H.newPellet();
    H.tracePellet(open.x - 4 * (i % 3), 1.0, open.z, yaw, pitch * 0.2, 90, targets, pel);
    const seg = map.segmentClear(ox, oy, oz, ox + dx * 20, oy + dy * 20, oz + dz * 20);
    const ap = H.autoPitch(open.x - 4, 1.0, open.z, 1.5707963 + (i % 7) * 0.01 - 0.03, 60, targets);
    rays.push({ ox, oy, oz, yaw, pitch, range, rs, seg, pel: [pel.t, pel.x, pel.y, pel.z, pel.target, pel.bin], ap, rc: map.raycastStatic(ox, oz, dx, dz, 30, 1, 2) });
  }
  probes.rays = rays;
  probes.targets = targets;
  probes.pellets = [[0.3, 0.1, 3, 0], [0.3, 0.1, 3, 1], [0.3, -0.2, 3, 4], [1.0, 0.0, 2, 0]].map(([y, p, w, k]) => { const o: any = { yaw: 0, pitch: 0 }; H.pelletDir(y, p, w, k, o); return [y, p, w, k, o.yaw, o.pitch]; });
  probes.pelletDamage = [[3, 2], [3, 8], [3, 18], [1, 50], [2, 5]].map(([w, t]) => [w, t, H.pelletDamage(w, t)]);
  probes.shotYaw = [[0.5, 2, 0], [0.5, 2, 1], [0.5, 2, 2], [0.5, 1, 7]].map(([a, w, t]) => [a, w, t, H.shotYaw(a, w, t)]);
  probes.shotHeight = [[open.x, 0, open.z, false, true], [open.x, 0, open.z, true, true], [open.x, 3, open.z, false, false]].map(([x, y, z, d, e]) => [x, y, z, d, e, H.shotHeight(x, y, z, d, e)]);
}
// lanes
{
  probes.connectors = [[0, 1], [3, 7], [10, 12]].map(([a, b]) => { const la = L.LANES[a], nx = la.next[0] ?? 0; const c = L.connector(L.LANES, a, nx); return [a, nx, c.len, c.pts.length]; });
}
writeFileSync(`${out}/golden-sim.json`, JSON.stringify({ fields: FIELDS, scenarios, probes }));
console.log("scenarios", scenarios.length, scenarios.map((s) => `${s.name}:${s.evAll}`).join(" "));
