// Collision smoothness probe: walk / drive a real predicted raccoon into walls, bins, poles, ramps, moving
// cars and townsfolk on a real dev-build cyg-server, and count what each contact costs the screen.
//
//   node --import ./test/ts-register.mjs test/collision.bench.mjs        (LEGACY_PHYS=1: car poses via the smoothed read)
//
// Per scenario: `corrections` (server patches that moved the prediction), `maxCorr` / `sumCorr` (m),
// `maxStep` (largest drawn move in one 60 Hz frame, m) and `jerk` (largest change of that move between
// two frames, m): what the eye sees as a pop.
import { Predict } from "../src/net/Predict.ts";
import { EID } from "../src/net/CygNet.ts";
import { compilePredict, EMPTY_WORLD, encodeWorld, RaccoonStepper } from "../src/net/PredictWasm.ts";
import { CAR_TYPES } from "../src/shared/constants.ts";
import { build, city, join, predictWasm, sleep, startServer, until } from "./harness.mjs";

const legacy = process.env.LEGACY_PHYS === "1"; // the pre-fix build: smoothed car poses, no townsfolk in the world, no memory of what the car hit
const { wasm } = build({ dev: true });
const srv = await startServer({ wasm });
const net = await join(srv.base, "Probe", 0, { checkSchema: false });
const buddy = await join(srv.base, "Buddy", 0, { checkSchema: false }); // (a round needs two)
const me = net.state.players.get(net.sessionId);
const module = await compilePredict(predictWasm());
const predict = new Predict(net);
const phys = new Predict(net, { name: "phys", ...(legacy ? {} : { smooth: false }) });
const tp = (x, z) => net.raw.msg.DbgTp({ x, z, y: 0, yaw: 0, with_yaw: false });
await until("live", () => net.state.round.phase === 2, 20000);

let rec, lastWorld = EMPTY_WORLD;
const stepper = await RaccoonStepper.create(module);
const knockedPoles = new Set(), ranOver = new Set(), seen = { poles: 0, ped: 0 };
const stats = { splats: 0 };
net.onMessage("splat", (m) => { if (m.n !== undefined && m.n !== null && m.n !== "" && m.n !== "-1") stats.splats++; });
const recent = [];
process.on("uncaughtException", (e) => {
  console.log("UNCAUGHT", e.message);
  for (const w of recent.slice(-40)) {
    try { stepper.step(new Float32Array(27), new Uint8Array([0, 0, 0, 100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), encodeWorld(w)); } catch (e2) { console.log("REPRO trap with world", JSON.stringify({ t: w.server_time, npcs: w.npcs, poles: w.poles_down, cars: w.cars.map((c) => [c.id, c.kind]) })); break; }
  }
  console.log("last world", JSON.stringify(recent.at(-1)).slice(0, 800));
  process.exit(1);
});
const worldNow = (serverTime) => {
  const mx = rec?.state.x ?? me.x, mz = rec?.state.z ?? me.z;
  const near = (x, z, r) => (x - mx) ** 2 + (z - mz) ** 2 <= r * r;
  const cars = [];
  for (const c of net.state.cars.values()) {
    const x = phys.value(c, "x"), z = phys.value(c, "z");
    if (!near(x, z, 30)) continue;
    const t = CAR_TYPES[c.kind];
    cars.push({ id: c.id, kind: c.kind, flags: (c.driver !== "" ? 1 : 0) | (c.state === 2 ? 2 : 0), x, z, yaw: phys.value(c, "yaw"), vx: phys.value(c, "vx"), vz: phys.value(c, "vz"), half_w: t.halfW, half_l: t.halfL, roof: t.roof });
  }
  cars.sort((a, b) => (a.x - mx) ** 2 + (a.z - mz) ** 2 - ((b.x - mx) ** 2 + (b.z - mz) ** 2));
  const poles_down = legacy ? [] : [...knockedPoles];
  const npcs = [];
  if (!legacy) for (const [key, n] of net.state.npcs) {
    if (ranOver.has(key) || n.state > 1 && n.state !== 3 || !near(n.x, n.z, 30)) continue;
    const o = { x: 0, y: 0, z: 0 };
    predict.readAt(n, ["x", "y", "z"], serverTime, o);
    npcs.push({ key: Number(key), ...o });
  }
  return { ...EMPTY_WORLD, server_time: serverTime, hp_full: me.hp >= 100 ? 1 : 0, cars: cars.slice(0, 16), poles_down, npcs: npcs.slice(0, 16) };
};
rec = await predict.reconciler(me, {
  input: net.input, wasm: module, entityId: me[EID], 
  world: (ctx) => (recent.push((lastWorld = worldNow(ctx.serverTime))), lastWorld), smoothMs: 60,
  onStep: ({ prev, cmd }) => {
    if (prev.mode !== 1) return;
    let o; try { o = stepper.outcome(prev, net.encodeFrame(cmd), lastWorld); } catch (e) { console.log("OUTCOME TRAP", JSON.stringify({ prev, npcs: lastWorld.npcs, poles: lastWorld.poles_down, cars: lastWorld.cars.length })); throw e; }
    if (legacy) { seen.poles += o.knocked.length; seen.ped += o.runOver.length; return; }
    for (const k of o.knocked) { knockedPoles.add(k.i); seen.poles++; }
    for (const h of o.runOver) { ranOver.add(String(h.key)); seen.ped++; }
  },
});

const nextFrame = () => new Promise((r) => { const mc = new MessageChannel(); mc.port1.onmessage = () => r(); mc.port2.postMessage(0); });
/** Run `ms` of the game's loop (60 Hz frames, 30 Hz steps) with `set` staging the input; returns the metrics. */
async function run(ms, set) {
  const c0 = rec.corrections, shown = [], mags = [];
  const end = performance.now() + ms;
  while (performance.now() < end) {
    const now = performance.now();
    Object.assign(net.input.data, { mx: 0, mz: 0, throttle: 0, steer: 0, fire: false, use: false, jump: false, sprint: false });
    set(net.input.data, now);
    const n = predict.tick(now);
    predict.setFrameTime(net.clock.renderNow());
    phys.setFrameTime(net.clock.renderNow());
    const k0 = rec.corrections;
    for (let i = 0; i < n; i++) net.input.send();
    if (rec.corrections > k0 || rec.lastCorrectionMag > 0) mags.push(rec.lastCorrectionMag);
    shown.push([predict.value(me, "x"), predict.value(me, "z")]);
    const t = performance.now();
    do { await nextFrame(); } while (performance.now() - t < 1000 / 60);
  }
  const d = shown.slice(1).map((p, i) => Math.hypot(p[0] - shown[i][0], p[1] - shown[i][1])).filter((v) => v < 4); // (a respawn / reset teleport is not a collision)
  const jerk = d.slice(1).map((v, i) => Math.abs(v - d[i]));
  const tp0 = mags.filter((m) => m >= 4).length; const small = mags.filter((m) => m < 4);
  return { corrections: rec.corrections - c0 - tp0, teleports: tp0, maxCorr: Math.max(0, ...small), sumCorr: small.reduce((a, b) => a + b, 0), maxStep: Math.max(0, ...d), jerk: Math.max(0, ...jerk), x: rec.state.x, z: rec.state.z };
}
async function place(x, z) {
  tp(x, z);
  await until("teleported", () => Math.abs(me.x - x) < 0.3 && Math.abs(me.z - z) < 0.3, 4000);
  rec.reset();
  await run(500, () => {});
  await until("settled", () => rec.pendingCount === 0, 3000);
}
const box = (px, pz) => city.boxes.some((b) => px > b.minX - 0.6 && px < b.maxX + 0.6 && pz > b.minZ - 0.6 && pz < b.maxZ + 0.6 && b.top > 0.5);
const clear = (x0, x1, z) => { for (let x = x0; x <= x1; x += 0.5) for (const dz of [-0.6, 0, 0.6]) if (box(x, z + dz)) return false; return true; };
const walk = (sprint) => (d) => { d.mx = 100; d.aim = Math.PI / 2; d.sprint = sprint; };

const results = [];
const report = (name, r) => { results.push({ name, ...r }); console.log(`${name.padEnd(26)} corr ${String(r.corrections).padStart(2)}  maxCorr ${r.maxCorr.toFixed(3)}  sumCorr ${r.sumCorr.toFixed(3)}  maxStep ${r.maxStep.toFixed(3)}  jerk ${r.jerk.toFixed(3)}`); };

// static props: approach from the west along +x over a free 5 m run
const walls = city.boxes.filter((b) => b.top >= 3 && b.maxX - b.minX > 4 && b.maxZ - b.minZ > 4 && clear(b.minX - 6, b.minX - 0.7, (b.minZ + b.maxZ) / 2));
const w0 = walls[0];
await place(w0.minX - 5, (w0.minZ + w0.maxZ) / 2);
report("wall (walk)", await run(2500, walk(false)));
const w1 = walls[Math.floor(walls.length / 2)];
await place(w1.minX - 5, (w1.minZ + w1.maxZ) / 2);
report("wall (sprint)", await run(2500, walk(true)));
const free = (x, z) => clear(x - 4, x - 1.2, z);
const bin = city.bins.find((b) => free(b.x, b.z)); await place(bin.x - 3.5, bin.z); report("bin", await run(2500, walk(true)));
const pole = city.poles.find((b) => free(b.x, b.z)); await place(pole.x - 3.5, pole.z); report("pole", await run(2500, walk(true)));
const ramp = city.ramps.filter((r) => r.solid && free(r.minX, r.cz))[0]; await place(ramp.minX - 3.5, ramp.cz); report("ramp", await run(2500, walk(true)));

// ---- driving: get into a parked car, then put it at a spot facing +x (yaw pi/2) and floor it
const parked = [...net.state.cars.values()].filter((c) => c.driver === "" && c.state === 0 && c.kind === 0);
async function enterCar() {
  let near = [];
  for (const spot of city.parking.slice(0, 8)) { tp(spot.x + 1, spot.z - 5); await sleep(1300); near = [...net.state.cars.values()].filter((c) => c.driver === "" && c.state === 0); if (near.length) break; }
  console.log("parked near", [...net.state.cars.values()].filter((c) => c.driver === "").map((c) => c.id).join(","));
  for (const c of [...net.state.cars.values()]) {
    if (c.driver !== "" || c.state !== 0) continue;
    const off = CAR_TYPES[c.kind].halfW + 0.8;
    await place(c.x + Math.cos(c.yaw) * off, c.z - Math.sin(c.yaw) * off);
    for (let tries = 0; tries < 3 && rec.state.mode !== 1; tries++) { await run(40, (d) => { d.use = true; d.aim = Math.PI; }); await run(400, () => {}); }
    await until("server agrees", () => me.mode === 1, 1500).catch(() => {});
    console.log("enter?", c.id, c.kind, c.driver, c.state, "car", c.x.toFixed(1), c.z.toFixed(1), c.yaw.toFixed(2), "me", rec.state.x.toFixed(1), rec.state.z.toFixed(1), "mode", rec.state.mode, "srv", me.mode, me.x.toFixed(1));
    if (rec.state.mode === 1) return true;
  }
  return false;
}
if (!(await enterCar())) console.log("could not enter a car");
else {
  const park = async (x, z) => {
    if (rec.state.mode !== 1 || me.mode !== 1) { rec.reset(); if (!(await enterCar())) throw new Error("lost the car"); }
    net.raw.msg.DbgTp({ x, z, y: 0, yaw: Math.PI / 2, with_yaw: true });
    await until("car moved", () => Math.abs(me.x - x) < 0.5 && Math.abs(me.z - z) < 0.5, 4000); rec.reset(); await run(400, () => {}); await until("settled", () => rec.pendingCount === 0, 3000);
  };
  const drive = (d) => { d.throttle = 45; d.aim = Math.PI / 2; };
  const attempt = async (label, x, z, ms = 3500) => { for (let k = 0; k < 3; k++) { await park(x, z); const r = await run(ms, drive); if (r.maxStep > 0.05) return r; console.log("  (car didn't move, retrying", label + ")"); } return null; };
  const wall = walls.find((b) => clear(b.minX - 22, b.minX - 0.7, (b.minZ + b.maxZ) / 2));
  const rw = await attempt("wall", wall.minX - 18, (wall.minZ + wall.maxZ) / 2); if (rw) report("car -> wall", rw);
  const bin = city.bins.find((b) => clear(b.x - 22, b.x - 1.2, b.z)); const rb = await attempt("bin", bin.x - 18, bin.z); if (rb) report("car -> bin", rb);
  const polesFree = city.poles.filter((b) => clear(b.x - 22, b.x - 1.2, b.z)).slice(0, 4);
  const pr = []; let kn = 0;
  for (const pole of polesFree) { const k0 = seen.poles; const r = await attempt("pole", pole.x - 18, pole.z); if (r) { pr.push(r); kn += seen.poles - k0; } }
  if (pr.length) { report(`car -> pole x${pr.length}`, { corrections: pr.reduce((a, t) => a + t.corrections, 0), maxCorr: Math.max(...pr.map((t) => t.maxCorr)), sumCorr: pr.reduce((a, t) => a + t.sumCorr, 0), maxStep: Math.max(...pr.map((t) => t.maxStep)), jerk: Math.max(...pr.map((t) => t.jerk)) }); console.log("  poles knocked (predicted by the step):", kn); }
  // townsfolk: the first npcs standing about, one run each, aimed straight at where they stand
  const peds = []; const seenNpc = new Set();
  for (const n of city.roads.nodes) {
    if (peds.length >= 24) break;
    net.raw.msg.DbgTp({ x: n.x - 30, z: n.z, y: 0, yaw: Math.PI / 2, with_yaw: true }); await sleep(900);
    for (const [id, np] of net.state.npcs) {
      if (peds.length >= 24 || seenNpc.has(id) || np.state > 1) continue;
      if (Math.hypot(np.x - me.x, np.z - me.z) > 40 || np.x < me.x + 12) continue;
      if (!clear(np.x - 20, np.x - 1, np.z)) continue;
      seenNpc.add(id);
      if (rec.state.mode !== 1) break; await park(np.x - 12, np.z);
      const sp0 = stats.splats, o0 = seen.ped; const r = await run(1900, drive); r.hit = seen.ped - o0; r.splat = stats.splats - sp0;
      peds.push(r);
      if (r.hit || r.splat || r.corrections) console.log(`  ped ${id}: corr ${r.corrections} maxCorr ${r.maxCorr.toFixed(3)} jerk ${r.jerk.toFixed(3)} predictedHits ${r.hit} serverSplats ${r.splat}`);
    }
  }
  const hits = peds.filter((r) => r.hit || r.splat);
if (peds.length) report(`car -> townsfolk x${peds.length} (${hits.length} hit)`, { corrections: hits.reduce((a, t) => a + t.corrections, 0), maxCorr: Math.max(0, ...hits.map((t) => t.maxCorr)), sumCorr: hits.reduce((a, t) => a + t.sumCorr, 0), maxStep: Math.max(0, ...hits.map((t) => t.maxStep)), jerk: Math.max(0, ...hits.map((t) => t.jerk)) });
}

// moving cars: stand in the road ahead of one driving along x, and walk into it (12 different cars)
const trials = [];
const movingX = (skip) => { for (const c of net.state.cars.values()) if (c.driver === "npc" && !skip.has(c.id) && Math.abs(c.vx) > 3 && Math.abs(c.vz) < 1) return c; return null; };
const used = new Set();
for (const n of city.roads.nodes) {
  if (trials.length >= 12) break;
  tp(n.x, n.z); await sleep(1200);
  const car = movingX(used);
  if (!car) continue;
  used.add(car.id);
  const dir = Math.sign(car.vx);
  await place(car.x + dir * 22, car.z);
  trials.push(await run(3500, (d) => { d.mx = -dir * 100; d.aim = Math.PI / 2; d.sprint = true; }));
  console.log(`  car ${car.id}: corr ${trials.at(-1).corrections} maxCorr ${trials.at(-1).maxCorr.toFixed(3)} jerk ${trials.at(-1).jerk.toFixed(3)}`);
}
if (trials.length) report(`moving cars x${trials.length} (worst)`, { corrections: trials.reduce((a, t) => a + t.corrections, 0), maxCorr: Math.max(...trials.map((t) => t.maxCorr)), sumCorr: trials.reduce((a, t) => a + t.sumCorr, 0), maxStep: Math.max(...trials.map((t) => t.maxStep)), jerk: Math.max(...trials.map((t) => t.jerk)) });

console.log(JSON.stringify({ legacy, results }));
buddy.leave(); net.leave();
await srv.stop();
process.exit(0);
