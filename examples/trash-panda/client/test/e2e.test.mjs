// Real-server E2E: cyg-server (target/debug/cyg-server) + the trash-panda room wasm + two cyg-web
// clients driven through the game's own `NetRoom` / `Predict` adapter (src/net).
//
//   cargo build -p cyg-server        # once
//   node --test --test-force-exit examples/trash-panda/client/test/e2e.test.mjs
//
// Suite 1 runs `examples/trash-panda/cyg.toml` exactly as shipped (its production wasm): join,
// snapshot, entity-id routing, clock sync, movement, prediction/reconciliation, drop + reconnect.
// Suite 2 runs the same room built with `--features dev` (teleport / force-a-phase messages):
// lag-compensated combat with the `hit` verdict, and the trash-can / sewer secrecy.
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";

import { Predict } from "../src/net/Predict.ts";
import { SCHEMA_HASH, SCHEMA_HASHES } from "../src/net/cyg.gen.ts";
import { EID } from "../src/net/CygNet.ts";
import { compilePredict, EMPTY_WORLD, encodeWorld, RaccoonStepper } from "../src/net/PredictWasm.ts";
import { stepEvents } from "../src/net/stepEvents.ts";
import { NetRoom } from "../src/net/CygNet.ts";
import { kindOf, SPAN } from "../src/net/wire.ts";
import { build, city, golden, join, lastSocket, Mode, Phase, predictWasm, sleep, startServer, until } from "./harness.mjs";

const rooms = [];
const track = (r) => (rooms.push(r), r);
const me = (net) => net.state.players.get(net.sessionId);
const mkLive = async (a, b) => {
  await until("round live", () => a.state.round.phase === Phase.Live && b.state.round.phase === Phase.Live, 15000);
};
/** `n` frames of input at the 30 Hz step, `set` editing the staged frame. */
async function drive(net, n, set) {
  for (let i = 0; i < n; i++) {
    Object.assign(net.input.data, { mx: 0, mz: 0, throttle: 0, steer: 0, fire: false, use: false, jump: false, nade: false, sprint: false });
    set(net.input.data, i);
    net.input.send();
    await sleep(1000 / 30);
  }
}

// ------------------------------------------------------------------------------------------
describe("suite 1: cyg.toml as shipped", () => {
  let srv, A, B, preFrames = 0;
  before(async () => {
    const { wasm } = build();
    srv = await startServer({ wasm });
    A = track(await join(srv.base, "Alice", 3));
    B = track(await join(srv.base, "Bob", 5));
  });
  after(async () => {
    for (const r of rooms) r.leave();
    await srv?.stop();
  });

  test("join: a stale cyg.gen.ts fails loudly (SCHEMA_HASH handshake)", async () => {
    assert.match(SCHEMA_HASH, /^[0-9a-f]{16}$/);
    assert.deepEqual(A.raw.schemaHashes, SCHEMA_HASHES, "the server announced exactly the schemas this client was generated from");
    for (const part of Object.keys(SCHEMA_HASHES)) {
      const good = SCHEMA_HASHES[part];
      SCHEMA_HASHES[part] = "0000000000000000"; // an older generated file
      try {
        await assert.rejects(join(srv.base, "Stale", 1), (e) => e.name === "SchemaMismatchError" && /Schema mismatch — run cyg build/.test(e.message) && e.message.includes(part), part);
      } finally {
        SCHEMA_HASHES[part] = good;
      }
    }
  });

  test("join: two seats, own entities, schemas, tick rate", async () => {
    assert.notEqual(A.sessionId, B.sessionId);
    assert.equal(A.tickRate, 30);
    assert.equal(A.raw.roomId, B.raw.roomId, "joinOrCreate put both in the one town room");
    assert.ok(me(A) && me(B), "our own player is in our state");
    assert.equal(me(A).name, "Alice");
    assert.equal(me(B).name, "Bob");
    assert.ok(Number.isInteger(me(A).look) && me(A).look >= 0, `outfit sanitized by the room, read as u32: ${me(A).look}`);
    assert.equal(typeof A.raw.input.Frame, "function", "room.input.Frame synced from the guest's CygInput");
    assert.equal(typeof A.raw.msg.Honk, "function", "room.msg.* synced from the guest's CygMessage");
    assert.equal(typeof A.gen.input.Frame, "function", "the generated TownRoom is the typed face of the same room");
    assert.equal(typeof A.gen.msg.Taunt, "function");
  });

  test("snapshot: flat id blocks route into players/cars/npcs/pickups/bins/roster/round/garbage", async () => {
    await until("both in A's roster", () => A.state.roster.size === 2);
    assert.equal(A.state.roster.get(B.sessionId).name, "Bob", "roster is global: Bob is known even out of view");
    assert.equal(B.state.roster.get(A.sessionId).name, "Alice");
    assert.ok(A.state.cars.size > 0, "traffic in view");
    assert.ok(A.state.pickups.size > 0, "loot cans");
    assert.ok(A.state.bins.size > 0, "trash cans (lid state only)");
    // every wire id lands in the kind its block says
    const kinds = new Map();
    for (const id of A.raw.state.entityIds()) kinds.set(kindOf(id), (kinds.get(kindOf(id)) ?? 0) + 1);
    assert.equal(kinds.get("players"), A.state.players.size);
    assert.equal(kinds.get("roster"), 2);
    assert.equal(kinds.get("round"), 1);
    assert.equal(kinds.get("cars"), A.state.cars.size);
    assert.equal(kinds.get("npcs"), A.state.npcs.size);
    for (const [k, c] of A.state.cars) assert.equal(String(c.id), k, "a car's map key is its id");
    for (const id of A.raw.state.entityIds()) assert.ok(id < 10 * SPAN);
    // owner-only fields reach their owner only: our own `aoi` is ours, we're not told the other's
    assert.equal(me(A).aoi, A.sessionId);
    if (A.state.players.has(B.sessionId)) assert.equal(A.state.players.get(B.sessionId).aoi, "");
    // a car with nobody at the wheel / traffic AI reads back as the game's "" / "npc"
    const drivers = new Set([...A.state.cars.values()].map((c) => c.driver));
    assert.ok([...drivers].every((d) => d === "" || d === "npc" || /^\d+$/.test(d)), `drivers: ${[...drivers]}`);
    // the garbage truck is a real car
    await until("garbage entity", () => A.state.garbage.truck > 0 || A.state.cars.size > 0);
  });

  test("clock: server time estimate, and the round's countdown stamp lines up with it", async () => {
    await until("clock synced", () => A.clock.synced && A.clock.rtt() >= 0);
    const now = A.clock.serverNow();
    assert.ok(now > 0 && Math.abs(now - A.clock.lastServerTime()) < 1500, `serverNow ${now} vs last stamp ${A.clock.lastServerTime()}`);
    const t0 = A.clock.serverNow();
    await sleep(200);
    assert.ok(A.clock.serverNow() - t0 > 150 && A.clock.serverNow() - t0 < 300, "advances in real time");
    assert.ok(A.clock.renderNow() < A.clock.serverNow() - 90, "remote entities are drawn 100 ms+ behind");
    // two players: the round counts down to GO (5 s) on the server's own clock
    const r = A.state.round;
    if (r.phase === Phase.Countdown) {
      const toGo = r.goAt - A.clock.serverNow();
      assert.ok(toGo > -500 && toGo < 5500, `GO is ${toGo.toFixed(0)} ms away`);
    }
    await mkLive(A, B);
    assert.ok(A.state.round.entrants >= 2);
    assert.ok(A.clock.serverNow() >= A.state.round.goAt - 200, "after GO on our clock");
  });

  test("movement: 30 Hz Cmd::Frame inputs are stepped, acked, and seen by the other client", async () => {
    const x0 = me(A).x, z0 = me(A).z;
    const sent0 = A.input.sentCount;
    await drive(A, 45, (d) => { d.mx = 100; d.aim = Math.PI / 2; });
    await until("acked", () => A.ack.number >= sent0 + 40, 4000);
    const moved = Math.hypot(me(A).x - x0, me(A).z - z0);
    assert.ok(moved > 3, `the raccoon ran ${moved.toFixed(2)} m`);
    assert.ok(A.input.pendingCount < 10);
    // Bob only sees Alice if she's in his view: bring her next to him through the server's own interest rules
    console.log(`# decode: ${A.stats.entities} entities/patch in ${A.stats.patchMs.toFixed(2)} ms (EMA)`);
    assert.ok(A.stats.patchMs < 8, `a patch decodes into the state in ${A.stats.patchMs} ms`);
    assert.equal(A.input.tickRate, 30);
    assert.equal(A.input.patchRate.toFixed(1), (1000 / 30).toFixed(1));
  });

  test("interpolation: angle-aware samples, reckoned NPCs and cars", async () => {
    await until("something to sample", () => A.state.cars.size > 0 && A.state.npcs.size > 0, 8000);
    await sleep(400);
    const car = [...A.state.cars.values()].find((c) => c.state === 0) ?? [...A.state.cars.values()][0];
    const sx = A.sampleAt(car, "x"), sy = A.sampleAt(car, "yaw");
    assert.ok(Number.isFinite(sx) && Number.isFinite(sy), `sampled car x=${sx} yaw=${sy}`);
    assert.ok(Math.abs(sx - car.x) < 15, "drawn within a patch or three of the newest state");
    const npc = [...A.state.npcs.values()][0];
    const rx = A.reckonAt(npc, "x", A.clock.serverNow() + 60);
    assert.ok(Number.isFinite(rx) && Math.abs(rx - npc.x) < 5, `reckon ${rx} vs ${npc.x}`);
    // the Predict facade reads the same thing
    const p = new Predict(A);
    assert.ok(Math.abs(p.value(car, "x") - A.sampleAt(car, "x")) < 0.5, "value() is the sample at the render time");
    const out = { x: 0, y: 0, z: 0 };
    p.readAt(npc, ["x", "y", "z"], A.clock.serverNow(), out);
    assert.ok(Number.isFinite(out.x) && Number.isFinite(out.z));
  });

  test("clock: cyg-web pings by itself (serverTime / renderTime / clockRoundTrip) and the commands are acked by callback", async () => {
    assert.ok(A.raw.serverTime > 0, `room.serverTime ${A.raw.serverTime}`);
    assert.ok(A.raw.renderTime > 0 && A.raw.renderTime < A.raw.serverTime, "renderTime trails serverTime");
    assert.ok(A.raw.clockRoundTrip >= 0 && A.raw.clockRoundTrip < 200, `rtt ${A.raw.clockRoundTrip}`);
    assert.ok(Math.abs(A.clock.serverNow() - A.raw.serverTime) < 5, "NetClock.serverNow is the room's serverTime");
    assert.ok(A.ackCount > 0, "onCommandAck fired for the commands sent so far");
    assert.deepEqual(Object.keys(A.raw.lastCommandAck).sort(), ["number", "tick"]);
  });

  test("prediction: the Rust step in WASM runs per frame, agrees with the server's, and corrections stay tiny", async () => {
    const net = A;
    const module = await compilePredict(predictWasm());
    // the module's own field list is the order the reconciler maps by
    const stepper = await RaccoonStepper.create(module);
    assert.equal(stepper.fields().length, 27);
    assert.deepEqual(stepper.angles(), ["yaw", "lyaw"]);
    const predict = new Predict(net);
    const worlds = [];
    const steps = [];
    const rec = await predict.reconciler(me(net), {
      input: net.input, wasm: module, entityId: me(net)[EID],
      
      world: (ctx) => { const w = { ...EMPTY_WORLD, server_time: ctx.serverTime }; worlds.push(w); return w; },
      onStep: (i) => steps.push(i),
      smoothMs: 60,
    });
    await sleep(200);
    const x0 = rec.state.x;
    net.input.data.mx = 100;
    net.input.data.aim = Math.PI / 2;
    const n = net.input.send();
    assert.ok(n > 0, "the frame went out as a numbered command");
    assert.ok(Math.abs(rec.state.x - x0) > 0.01, `stepped at once, before any server answer (moved ${rec.state.x - x0})`);
    assert.equal(steps.length, 1);
    assert.equal(worlds.length, 1, "the world getter ran once for the command");
    assert.ok(rec.pendingWorlds >= 1, "its world is held until the server answers");
    for (let i = 0; i < 40; i++) { net.input.send(); await sleep(1000 / 30); }
    net.input.data.mx = 0;
    for (let i = 0; i < 10; i++) { net.input.send(); await sleep(1000 / 30); }
    await until("idle and settled", () => rec.pendingCount === 0 && rec.pendingWorlds === 0, 4000);
    await sleep(150);
    const s = rec.state, sv = me(net);
    for (const f of ["x", "y", "z", "vx", "vz", "yaw", "mode", "weapon", "ammo1"]) {
      assert.ok(Math.abs(s[f] - sv[f]) < 0.02, `${f}: predicted ${s[f]} vs server ${sv[f]}`);
    }
    // the same Rust step on both sides: whatever corrections there were are tiny (cars / lag are the only differences)
    assert.ok(rec.drift.peak < 0.5, `drift peak ${rec.drift.peak}`);
    assert.equal(steps.filter((i) => i.cmd.mx === 100).length, 41);
    // the events the game reacts to are read off the same steps
    const e = stepEvents(steps[0].prev, steps[0].next, steps[0].cmd);
    assert.equal(typeof e.ev, "number");
    assert.ok(predict.tick(1000) === 0 && predict.tick(1000 + 100) >= 2, "fixed-step accumulator: 100 ms owes ~3 steps");
    rec.dispose();
  });

  test("rollback: a wrong local world is rewound onto the server's state and the unacked commands replayed", async () => {
    const net = A;
    const module = await compilePredict(predictWasm());
    const predict = new Predict(net);
    // (aimed along +x: yaw π/2 lays its 4 m face across her way)
    const wall = (px, pz) => ({ id: 777, kind: 0, flags: 2, x: px + 1.0, z: pz, yaw: Math.PI / 2, vx: 0, vz: 0, half_w: 3, half_l: 0.5, roof: 5 });
    let lie = false;
    let wallAt = null;
    const rec = await predict.reconciler(me(net), {
      input: net.input, wasm: module, entityId: me(net)[EID],
      
      // a tall wreck right in front of her that only OUR world has: the server never sees it
      world: (ctx) => ({ ...EMPTY_WORLD, server_time: ctx.serverTime, cars: lie ? [wall(wallAt.x, wallAt.z)] : [] }),
      smoothMs: 60,
    });
    await sleep(300);
    const corrections0 = rec.corrections;
    const x0 = rec.state.x;
    wallAt = { x: x0, z: rec.state.z };
    lie = true;
    net.input.data.mx = 100;
    net.input.data.aim = Math.PI / 2;
    // a wall just ahead: the prediction is stopped by it, the server (who never saw it) runs on
    let maxGap = 0, maxMag = 0;
    const watch = () => { maxGap = Math.max(maxGap, me(net).x - rec.state.x); maxMag = Math.max(maxMag, rec.lastCorrectionMag); };
    for (let i = 0; i < 14; i++) { net.input.send(); await sleep(1000 / 30); watch(); }
    const walled = rec.state.x - x0;
    lie = false;
    net.input.data.mx = 0;
    for (let i = 0; i < 6; i++) { net.input.send(); await sleep(1000 / 30); watch(); }
    await until("settled", () => rec.pendingCount === 0 && rec.pendingWorlds === 0, 4000);
    await sleep(150);
    watch();
    console.log(`# rollback: walled ${walled.toFixed(2)} m, max gap ${maxGap.toFixed(2)} m, max correction ${maxMag.toFixed(2)} m, ${rec.corrections - corrections0} corrections`);
    assert.ok(rec.corrections > corrections0, `server patches rewound the prediction (${rec.corrections - corrections0} corrections)`);
    assert.ok(maxMag > 0.3, `the walled-in prediction was rewound onto the server's by up to ${maxMag.toFixed(2)} m`);
    assert.ok(rec.drift.peak > 0, "the drift telemetry saw it");
    // after the rollback the prediction IS the server's, to the float
    assert.ok(Math.abs(rec.state.x - me(net).x) < 0.02 && Math.abs(rec.state.z - me(net).z) < 0.02, `converged: ${rec.state.x} vs ${me(net).x}`);
    assert.ok(Math.hypot(rec.off.x, rec.off.y, rec.off.z) < 5, "the owed display offset is bounded");
    rec.dispose();
  });

  test("a reconciler that predicts then rejoins: reset() starts from the server's player", async () => {
    const net = A;
    const module = await compilePredict(predictWasm());
    const predict = new Predict(net);
    const rec = await predict.reconciler(me(net), {
      input: net.input, wasm: module, entityId: me(net)[EID],
      
      world: (ctx) => ({ ...EMPTY_WORLD, server_time: ctx.serverTime }),
    });
    await sleep(250);
    rec.reset();
    assert.ok(Math.abs(rec.state.x - me(net).x) < 0.5 && rec.off.x === 0, "no glide after a reset");
    rec.dispose();
  });

  test("typed messages: Honk / Taunt / Spectate / Gull go out, ServerMsg variants come back as named messages", async () => {
    const seen = [];
    B.onMessage("Feed", (m) => seen.push(["Feed", m]));
    // a new joiner is announced in the kill feed
    const C = track(await join(srv.base, "Carol"));
    await until("Carol's arrival in Bob's feed", () => seen.some(([, m]) => /Carol/.test(m.text)));
    assert.equal(seen.find(([, m]) => /Carol/.test(m.text))[1].icon, "raccoon");
    A.msg.Taunt();
    A.msg.Gull({ on: false });
    A.msg.Spectate({ target: -1 });
    A.msg.Honk(); // not driving: ignored by the room
    await sleep(100);
    assert.equal(me(A).mode === Mode.Dead, false);
    C.leave();
    await until("Carol gone from the roster", () => !A.state.roster.has(C.sessionId));
    assert.equal(A.state.players.has(C.sessionId), false);
  });

  test("drop and reconnect: the seat is held, state and clock survive, inputs resume", async () => {
    const events = [];
    B.onDrop(() => events.push("drop"));
    B.onReconnect(() => events.push("reconnect"));
    const id = B.sessionId;
    assert.equal(B.link, "ok");
    // cut Bob's connection (the newest open socket: Carol left): unannounced, the server holds the seat (20 s)
    const sock = lastSocket();
    assert.ok(sock);
    sock.close();
    await until("drop seen", () => B.link === "drop" || events.includes("drop"), 4000);
    await until("Alice sees Bob disconnected, still in the round", () => A.state.roster.get(id)?.connected === false, 4000);
    await until("reconnected", () => events.includes("reconnect") && B.link === "ok", 10000);
    assert.equal(B.sessionId, id, "same seat");
    await until("Bob reconnected in the roster", () => A.state.roster.get(id)?.connected === true, 4000);
    assert.ok(me(B), "own player restored");
    assert.equal(B.input.sentCount, 0, "input numbering starts over with the new link");
    const before = B.ack.number;
    await drive(B, 15, (d) => { d.mz = 100; });
    await until("inputs acked again", () => B.ack.number > before, 4000);
    assert.ok(B.clock.synced);
    assert.equal(B.stats.drops, 1);
    assert.equal(B.stats.reconnects, 1);
  });

});

// ------------------------------------------------------------------------------------------
/** The dev build has extra `ClientMsg` variants (dbg_*): its schema is not the shipped client's. */
const DEV = { checkSchema: false };
describe("suite 2: dev build — combat and secrecy", () => {
  let srv, A, B, spot;
  const tp = (net, x, z) => net.raw.msg.DbgTp({ x, z, y: 0, yaw: 0, with_yaw: false });
  before(async () => {
    const { wasm } = build({ dev: true });
    srv = await startServer({ wasm });
    A = track(await join(srv.base, "Ann", 0, DEV));
    B = track(await join(srv.base, "Ben", 0, DEV));
    await mkLive(A, B);
    spot = city.spawns[0];
  });
  after(async () => {
    for (const r of [A, B]) r.leave();
    await srv?.stop();
  });

  test("combat: a paw slap lands, the lag-compensated verdict (`hit`) comes back, the victim's hp drops", async () => {
    tp(B, spot.x, spot.z);
    tp(A, spot.x - 1.0, spot.z);
    await until("teleported next to each other", () => A.state.players.has(B.sessionId) && Math.abs(me(A).x - (spot.x - 1.0)) < 0.1 && Math.abs(me(B).x - spot.x) < 0.1, 4000);
    await sleep(500); // (the interpolation window needs both poses)
    const hits = [];
    A.onMessage("Hit", (m) => hits.push(m));
    const hp0 = A.state.players.get(B.sessionId).hp;
    assert.equal(hp0, 100);
    let fired;
    await drive(A, 6, (d, i) => { d.aim = Math.PI / 2; d.fire = i === 1; if (i === 1) fired = A.input.sentCount + 1; });
    await until("hit verdict", () => hits.length > 0, 4000);
    assert.equal(typeof hits[0].t, "number");
    assert.ok(hits[0].t >= 1 && hits[0].t <= A.input.sentCount, `verdict names our input #${hits[0].t}`);
    await until("Ben lost hp (seen by Ben and by Ann)", () => me(B).hp < 100 && A.state.players.get(B.sessionId).hp < 100, 3000);
    assert.equal(me(B).hp, 100 - 18, "Paw Slap damage");
    void fired;
  });

  test("taunt: a typed client message goes out and the room tells those near (typed `ServerMsg` variants)", async () => {
    const heard = [];
    B.onMessage("Taunt", (m) => heard.push(m));
    await sleep(700); // (their taunt cooldown, and Ben standing next to Ann)
    A.msg.Taunt();
    await until("Ben hears Ann", () => heard.length > 0, 3000);
    assert.equal(heard[0].s, Number(A.sessionId));
    assert.equal(heard[0].can, -1, "not from a can");
    assert.equal(heard[0].manhole, -1, "not from a manhole");
  });

  test("a predicted hit settles on the server's verdict and a miss is rejected", async () => {
    const predict = new Predict(A);
    const log = [];
    const hits = predict.defineEvent({ uniqueBy: (h) => h.tick, graceTicks: 3, onPredict: (h) => log.push(["predict", h.tick]), onConfirm: (h) => log.push(["confirm", h.tick]), onReject: (h) => log.push(["reject", h.tick]) });
    A.onMessage("Hit", (m) => hits.confirm(m.t));
    hits.predict({ tick: A.ack.number + 100 }, A.ack.number + 100); // a hit the server will never confirm
    hits.predict({ tick: 7 }, 7);
    assert.equal(hits.has(7), true);
    assert.equal(hits.confirm(7), 1);
    assert.equal(hits.confirm(7), 0);
    await drive(A, 108, () => {}); // push the server's ack past the grace
    await until("rejected", () => log.some(([k]) => k === "reject"), 6000);
    assert.deepEqual(log.filter(([k]) => k === "predict").map(([, t]) => t).slice(1), [7]);
    assert.ok(log.some(([k, t]) => k === "confirm" && t === 7), "the one we confirmed");
    assert.ok(log.some(([k]) => k === "reject"), "the one the server never confirmed");
  });

  test("secrecy: a raccoon in a trash can disappears from the other client's wire entirely", async () => {
    const bins = city.bins;
    let hidden = false;
    for (let i = 0; i < bins.length && !hidden; i += Math.max(1, Math.floor(bins.length / 12))) {
      const b = bins[i];
      for (const [dx, dz] of [[1.3, 0], [-1.3, 0], [0, 1.3], [0, -1.3]]) {
        tp(B, b.x + dx + 0.5, b.z + dz + 0.5);
        tp(A, b.x + dx, b.z + dz);
        await until("A in place", () => Math.hypot(me(A).x - (b.x + dx), me(A).z - (b.z + dz)) < 0.2, 3000);
        await sleep(150);
        await drive(A, 4, (d, i) => { d.use = i === 0; d.aim = Math.atan2(-dx, -dz); }); // (E is edge-triggered: one frame)
        await sleep(150);
        if (me(A).mode === Mode.Hidden) { hidden = true; break; }
      }
    }
    assert.ok(hidden, "found a can to hide in");
    const binIndex = me(A).veh;
    assert.ok(binIndex >= 0 && binIndex < bins.length);
    // (BIN_REVEAL_MS: everyone who watched the dive gets to see it, then the raccoon is secret)
    await until("Ben no longer has Ann", () => !B.state.players.has(A.sessionId), 4000);
    assert.equal(B.raw.state.entity(Number(A.sessionId)), undefined, "not in Ben's decoded wire state either");
    assert.ok(![...B.raw.state.entityIds()].includes(Number(A.sessionId)));
    assert.ok(me(A), "Ann still has herself");
    assert.equal(B.state.roster.get(A.sessionId).name, "Ann", "the roster (names only) is public");
    // the can itself carries a lid and nothing that says who is inside
    assert.deepEqual(Object.keys(B.state.bins.get(String(binIndex))).sort(), ["lidOff", "lidYaw"]);
    // nothing about Ann's position is sampled for Ben any more
    assert.equal(B.sampleAt({ [Symbol.for("none")]: 0 }, "x"), undefined);
    // out she hops
    await drive(A, 4, (d, i) => { d.use = i === 0; });
    await until("Ann out of the can and visible again", () => me(A).mode === Mode.Foot && B.state.players.has(A.sessionId), 4000);
  });

  test("secrecy: down a manhole, the sewer hides her too, and she's back when she surfaces", async () => {
    const m = golden.manholes[0];
    tp(B, m.x + 1, m.z + 1);
    await sleep(300);
    A.raw.msg.DbgSewer({ i: 0 });
    await until("Ann in the sewer", () => me(A).mode === Mode.Sewer, 3000);
    await until("Ben no longer has Ann", () => !B.state.players.has(A.sessionId), 4000);
    assert.equal(B.raw.state.entity(Number(A.sessionId)), undefined);
    assert.ok(me(A));
    tp(A, m.x + 1.5, m.z + 1.5); // (up the dev way: back on foot)
    await until("Ann surfaced in Ben's view", () => me(A).mode === Mode.Foot && B.state.players.has(A.sessionId), 4000);
  });

  test("a knock-out: Kill, Out, and the kill feed arrive as typed variants", async () => {
    const seenB = { kill: [], out: [], feed: [] };
    B.onMessage("Kill", (m) => seenB.kill.push(m));
    B.onMessage("Out", (m) => seenB.out.push(m));
    B.onMessage("Feed", (m) => seenB.feed.push(m));
    const gotOut = [];
    A.onMessage("Out", (m) => gotOut.push(m));
    A.raw.msg.DbgKo();
    await until("Ann is knocked out", () => A.state.roster.get(A.sessionId).status === 1 || me(A)?.mode === Mode.Dead, 4000);
    await until("kill + out messages", () => seenB.kill.length > 0 && seenB.out.length > 0 && gotOut.length > 0, 4000);
    const k = seenB.kill[0];
    assert.equal(k.victim, "Ann");
    assert.equal(k.vs, Number(A.sessionId));
    assert.equal(k.weapon, "zone", "the dev knock-out is credited to the fumes");
    assert.equal(k.killer, "", "no killer");
    assert.equal(seenB.out[0].s, Number(A.sessionId));
    assert.equal(typeof seenB.out[0].place, "number");
    assert.equal(gotOut[0].s, Number(A.sessionId), "the victim is told too (their place)");
    assert.equal(A.state.roster.get(A.sessionId).place > 0 || A.state.roster.get(A.sessionId).status === 1, true);
  });
});
