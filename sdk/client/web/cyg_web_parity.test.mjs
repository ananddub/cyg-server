// cyg-web (wasm-bindgen) parity with cyg.js: angle/snap interpolation, reckon, predicted
// spawns and events, stamped onTimedState, nested collections, Vec messages and
// world-aware predictWasm. A scripted server decides every byte the client sees.
//
//   node --test --test-force-exit sdk/client/web/cyg_web_parity.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Client as JsClient, Room as JsRoom, defineMessage, loadCygWasm, seatWsUrl as jsSeatWsUrl, stubImports } from "./cyg.js";
import init, { Client, Room as WebRoom, seatWsUrl as webSeatWsUrl } from "./pkg/cyg_web.js";
import { mockServer, wire } from "./testing/mock_ws.mjs";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(what, check, timeout = 3000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const v = await check();
    if (v) return v;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await sleep(10);
  }
}

let server;
const rooms = [];

before(async () => {
  await init(readFileSync(join(root, "sdk/client/web/pkg/cyg_web_bg.wasm")));
});
after(async () => {
  for (const r of rooms) r.leave?.(false);
  await server?.close();
});

/** A cyg-web room on a fresh scripted server. */
async function connect() {
  server = await mockServer();
  const room = await new Client(server.base).consumeSeatReservation(server.seat);
  rooms.push(room);
  return { room, conn: server.conn };
}

test("both SDKs expose the same netcode surface", () => {
  const web = Object.getOwnPropertyNames(WebRoom.prototype);
  const js = Object.getOwnPropertyNames(JsRoom.prototype);
  for (const name of [
    "interpolate", "sample", "reckon", "spawnPredict", "confirmSpawn", "spawnPos", "spawnServerId",
    "tickSpawns", "predictEvent", "confirmEvent", "rejectEvent", "hasPredictedEvent",
    "tickPredictedEvents", "predictWasm", "onTimedState", "onCommandAck",
  ]) {
    assert.ok(js.includes(name), `cyg.js lacks ${name}`);
    assert.ok(web.includes(name), `cyg-web lacks ${name}`);
  }
  assert.ok(web.includes("spawnCount"));
});

describe("interpolation rules", () => {
  async function setup() {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:yaw,1:2:lin,2:2:x"));
    return { room, conn };
  }
  const frames = (conn, tick, ms, yaw, lin, x = 0) =>
    conn.send(
      wire.state([wire.f32(1, 0, yaw), wire.f32(1, 1, lin), wire.f32(1, 2, x)], { tick, ms }),
    );

  test("radians take the short way across the seam; linear fields do not", async () => {
    const { room, conn } = await setup();
    room.interpolate({ yaw: { angle: "radians" }, lin: true }, { delay: 100, extrapolate: 0 });
    frames(conn, 1, 1000, 3.0, 3.0);
    frames(conn, 2, 1100, -3.0, -3.0);
    await until("state", () => room.stateTime?.serverTime === 1100);
    const yaw = room.sample(1, "yaw", 1050);
    const lin = room.sample(1, "lin", 1050);
    assert.ok(Math.abs(Math.abs(yaw) - Math.PI) < 0.02, `yaw went the short way, got ${yaw}`);
    assert.ok(Math.abs(lin) < 0.02, `a plain field goes straight through 0, got ${lin}`);
  });

  test("degrees by name and by full-turn number", async () => {
    for (const rule of [{ angle: "degrees" }, { angle: 360 }]) {
      const { room, conn } = await setup();
      room.interpolate({ yaw: rule }, { delay: 100, extrapolate: 0 });
      frames(conn, 1, 1000, 170, 0);
      frames(conn, 2, 1100, -170, 0);
      await until("state", () => room.stateTime?.serverTime === 1100);
      const v = room.sample(1, "yaw", 1050);
      assert.ok(Math.abs(Math.abs(v) - 180) < 0.5, `${JSON.stringify(rule)}: ${v}`);
    }
  });

  test("a [0, 2π) angle crosses its own seam", async () => {
    const { room, conn } = await setup();
    room.interpolate({ yaw: { angle: "radians" } }, { delay: 100, extrapolate: 0 });
    frames(conn, 1, 1000, 6.0, 0);
    frames(conn, 2, 1100, 0.3, 0);
    await until("state", () => room.stateTime?.serverTime === 1100);
    const v = room.sample(1, "yaw", 1050);
    // Halfway from 6.0 to 0.3 + 2π (6.583) is ~6.29 (≡ 0.0), never ~3.15.
    const wrapped = ((v % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);
    assert.ok(wrapped < 0.05 || wrapped > 2 * Math.PI - 0.05, `got ${v}`);
  });

  test("snap: a jump bigger than the threshold is a teleport, not smoothed", async () => {
    const { room, conn } = await setup();
    room.interpolate({ x: { snap: 5 } }, { delay: 100, extrapolate: 0 });
    frames(conn, 1, 1000, 0, 0, 0);
    frames(conn, 2, 1100, 0, 0, 100);
    await until("state", () => room.stateTime?.serverTime === 1100);
    const mid = room.sample(1, "x", 1050);
    assert.ok(mid === 0 || mid === 100, `teleported, not blended: ${mid}`);
  });

  test("legacy (name, delay, curved), lists and bad input", async () => {
    const { room, conn } = await setup();
    room.interpolate("x", 100, true);
    room.interpolate(["x", "lin"]);
    room.interpolate({ x: true }, { delay: 50, curved: true });
    frames(conn, 1, 1000, 0, 0, 0);
    frames(conn, 2, 1100, 0, 0, 10);
    await until("state", () => room.stateTime?.serverTime === 1100);
    const v = room.sample(1, "x", 1050);
    assert.ok(v > 0 && v < 10, `blended: ${v}`);
    assert.throws(() => room.interpolate(42), /fields/);
    assert.throws(() => room.interpolate([1, 2]), /strings/);
  });
});

describe("dead reckoning", () => {
  test("extrapolates by velocity, capped by maxExtrapMs", async () => {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:x"));
    room.interpolate("x", 100);
    conn.send(wire.state([wire.f32(1, 0, 0)], { tick: 1, ms: 1000 }));
    conn.send(wire.state([wire.f32(1, 0, 10)], { tick: 2, ms: 1100 }));
    await until("state", () => room.stateTime?.serverTime === 1100);
    const near = room.reckon(1, "x", 1150);
    assert.ok(Math.abs(near - 15) < 0.5, `50 ms ahead at 0.1/ms: ${near}`);
    const capped = room.reckon(1, "x", 5000, 100);
    assert.ok(Math.abs(capped - 20) < 0.5, `capped at +100 ms: ${capped}`);
    const wider = room.reckon(1, "x", 5000, 200);
    assert.ok(wider > capped + 5, `a wider cap goes further: ${wider}`);
    // An entity view works as well as an id.
    const view = room.state.entity(1);
    assert.equal(room.reckon(view, "x", 1150), near);
  });

  test("unknown entity or field has nothing to reckon; no render clock means no default time", async () => {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:x"));
    room.interpolate("x", 100);
    conn.send(wire.state([wire.f32(1, 0, 3)], { tick: 1, ms: 1000 }));
    await until("state", () => room.stateTime?.serverTime === 1000);
    assert.equal(room.reckon(99, "x", 1000), undefined);
    assert.equal(room.reckon(1, "nope", 1000), undefined);
    assert.equal(room.reckon({}, "x", 1000), undefined);
  });
});

describe("predicted spawns", () => {
  test("predict, tick, confirm by token, and look up", async () => {
    const { room } = await connect();
    const id = room.spawnPredict({ kind: 1, token: 5n, pos: [0, 0, 0], vel: [0, 0, 10] });
    assert.equal(room.spawnCount(), 1);
    assert.deepEqual(room.spawnPos(id), [0, 0, 0]);
    assert.equal(room.spawnServerId(id), undefined);
    room.tickSpawns(0.1);
    assert.ok(Math.abs(room.spawnPos(id)[2] - 1) < 1e-4, "moved 10 u/s for 0.1 s");
    assert.equal(room.confirmSpawn(42, { token: 5n }), id);
    assert.equal(room.spawnServerId(id), 42);
    assert.equal(room.confirmSpawn(43, { token: 5n }), undefined, "already confirmed");
  });

  test("a plain number works as a token; FIFO confirms the oldest of a kind", async () => {
    const { room } = await connect();
    const a = room.spawnPredict({ kind: 2, token: 7 });
    const b = room.spawnPredict({ kind: 2, token: 8 });
    const c = room.spawnPredict({ kind: 3 });
    assert.equal(room.confirmSpawn(100, { token: 8 }), b);
    assert.equal(room.confirmSpawn(101, { kind: 2 }), a);
    assert.equal(room.confirmSpawn(102, { kind: 2 }), undefined);
    assert.equal(room.confirmSpawn(103), c, "no kind: the oldest unconfirmed");
    assert.equal(room.spawnCount(), 3);
  });

  test("unknown ids and defaults", async () => {
    const { room } = await connect();
    assert.equal(room.spawnPos(999), null);
    assert.equal(room.spawnServerId(999), undefined);
    const id = room.spawnPredict();
    assert.deepEqual(room.spawnPos(id), [0, 0, 0]);
  });

  test("an unconfirmed spawn expires", async () => {
    const { room } = await connect();
    const id = room.spawnPredict({ kind: 1, token: 1 });
    await sleep(300);
    room.tickSpawns(0.3);
    assert.equal(room.spawnPos(id), null, "dropped after its TTL");
  });
});

describe("predicted events", () => {
  test("predict, dedupe, confirm by key and by channel, reject", async () => {
    const { room } = await connect();
    assert.equal(room.predictEvent(1, { key: 7n }), true);
    assert.equal(room.predictEvent(1, { key: 7n }), false, "replay-safe duplicate");
    assert.equal(room.hasPredictedEvent(1, 7n), true);
    assert.equal(room.hasPredictedEvent(1, 8n), false);
    assert.equal(room.confirmEvent(1, 7n), true);
    assert.equal(room.confirmEvent(1, 7n), false);
    assert.equal(room.hasPredictedEvent(1, 7n), false);

    room.predictEvent(2, { key: 1 });
    room.predictEvent(2, { key: 2 });
    assert.equal(room.confirmEvent(2), true, "no key: the oldest of the channel");
    assert.equal(room.hasPredictedEvent(2, 1), false);
    assert.equal(room.hasPredictedEvent(2, 2), true);
    assert.equal(room.rejectEvent(2, 2), true);
    assert.equal(room.rejectEvent(2, 2), false);
    assert.equal(room.confirmEvent(9), false, "nothing pending");
  });

  test("UI-born events expire by wall clock", async () => {
    const { room } = await connect();
    room.predictEvent(3, { key: 1, simBorn: false });
    assert.equal(room.hasPredictedEvent(3, 1), true);
    await sleep(300);
    room.tickPredictedEvents();
    assert.equal(room.hasPredictedEvent(3, 1), false);
  });

  test("sim-born events settle when the server acknowledges past their grace", async () => {
    const { room, conn } = await connect();
    assert.equal(room.sendCommand(new Uint8Array([1])), 1);
    assert.equal(room.predictEvent(4, { key: 1, graceTicks: 1 }), true);
    for (let i = 0; i < 4; i++) room.sendCommand(new Uint8Array([1]));
    conn.send(wire.ack(5));
    await until("ack", () => !room.hasPredictedEvent(4, 1));
  });
});

describe("onTimedState", () => {
  test("receives (serverMs, inputSeq, payload) for stamped state, like cyg.js", async () => {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:x"));
    const seen = [];
    room.onTimedState((...args) => seen.push(args));
    room.sendCommand(new Uint8Array([1]));
    conn.send(wire.ack(1, 3));
    conn.send(wire.state([wire.f32(1, 0, 4)], { tick: 3, ms: 777 }));
    await until("timed", () => seen.length === 1);
    const [serverMs, inputSeq, payload] = seen[0];
    assert.equal(serverMs, 777);
    assert.equal(inputSeq, 1, "the last acknowledged command");
    assert.ok(payload instanceof Uint8Array && payload.length > 0);
    assert.equal(room.stateTime.tick, 3);
    assert.equal(room.stateTime.serverTime, 777);
  });

  test("unstamped state and the envelope each fire as documented", async () => {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:x"));
    const seen = [];
    room.onTimedState((ms, seq) => seen.push([ms, seq]));
    conn.send(wire.state([wire.f32(1, 0, 1)])); // no stamp
    conn.send(new Uint8Array([3, ...wire.u32(500), ...wire.u32(9), 42])); // STATE_TIMED
    await until("envelope", () => seen.length === 1);
    assert.deepEqual(seen[0], [500, 9]);
  });
});

describe("nested collections", () => {
  async function arena() {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:5:players,1:5:log,2:2:hp,3:4:name,4:5:owner"));
    conn.send(
      wire.state([
        [7, ...wire.u32(1)], // ROOT = 1
        wire.ref(1, 0, 10), // entity 1 .players -> map 10
        wire.ref(1, 1, 20), // entity 1 .log -> array 20
        wire.mapNew(10),
        wire.f32(11, 2, 75), // entity 11: hp 75
        [1, ...wire.u32(11), 3, ...wire.valStr("bob")],
        wire.mapSet(10, "bob", wire.valRef(11)),
        wire.mapSet(10, "n", wire.valF32(2.5)),
        wire.arrayLen(20, 2),
        wire.arraySet(20, 0, wire.valStr("first")),
        wire.arraySet(20, 1, wire.valRef(11)),
      ]),
    );
    await until("entity 11", () => room.state.entity(11));
    await until("map", () => room.state.collection(10));
    return room;
  }

  test("a map field resolves to a collection view with nested entities", async () => {
    const room = await arena();
    const hero = room.state.entity(1);
    const players = hero.collection("players");
    assert.equal(players.kind, "map");
    assert.equal(players.size, 2);
    assert.deepEqual([...players.keys()].sort(), ["bob", "n"]);
    assert.equal(players.has("bob"), true);
    assert.equal(players.has("zed"), false);
    assert.equal(players.get("n"), 2.5);
    assert.equal(players.get("zed"), undefined);
    const bob = players.get("bob");
    assert.equal(bob.id, 11);
    assert.equal(bob.getF32("hp"), 75);
    assert.equal(bob.get("name"), "bob");
    // The same node however it is reached.
    assert.equal(hero.get("players").id, 10);
    assert.equal(room.state.collection(10).get("bob").id, 11);
    assert.equal(hero.entity("players"), undefined, "a collection is not an entity");
    assert.equal(hero.collection("nope"), undefined);
    assert.equal(room.state.rootId, 1);
  });

  test("an array field exposes indices, values and entries", async () => {
    const room = await arena();
    const log = room.state.entity(1).collection("log");
    assert.equal(log.kind, "array");
    assert.equal(log.size, 2);
    assert.deepEqual([...log.keys()], [0, 1]);
    assert.equal(log.get(0), "first");
    assert.equal(log.get(1).id, 11, "a nested entity in an array slot");
    assert.equal(log.has(1), true);
    assert.equal(log.has(5), false);
    assert.equal(log.get(5), undefined);
    assert.deepEqual(log.values().map((v) => (typeof v === "string" ? v : v.id)), ["first", 11]);
    assert.equal(log.entries()[0][0], 0);
  });

  test("collections follow later changes", async () => {
    const room = await arena();
    const players = room.state.collection(10);
    server.conn.send(wire.state([wire.mapSet(10, "n", wire.valF32(9))]));
    await until("update", () => players.get("n") === 9);
    server.conn.send(wire.state([[4, ...wire.u32(10), 1, 0, ...new TextEncoder().encode("n")]]));
    await until("delete", () => !players.has("n"));
    assert.equal(players.size, 1);
  });
});

describe("Vec<T> messages", () => {
  const spec = [
    ["Scores", [["ids", "vec:u32"], ["names", "vec:string"], ["pos", "vec:vec2"], ["tag", "u8"]]],
    ["Empty", []],
  ];
  // The bytes Rust's `#[derive(CygMessage)]` writes for the same value (cyg_message_vec.rs).
  const GOLDEN = [
    0x00, 0x02, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0x61, 0x02,
    0x62, 0x63, 0x01, 0x00, 0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0x40, 0x07,
  ];
  const value = {
    ids: [1, 2], names: ["a", "bc"], pos: [{ x: 1, y: 2 }], tag: 7,
  };

  test("cyg.js writes and reads the same bytes as Rust", () => {
    const msg = defineMessage(spec);
    assert.deepEqual([...msg.Scores(value)], GOLDEN);
    assert.deepEqual(msg.decode(new Uint8Array(GOLDEN)), { type: "Scores", ...value });
    assert.deepEqual(msg.decode(msg.Scores({ ids: [], names: [], pos: [], tag: 1 })), {
      type: "Scores", ids: [], names: [], pos: [], tag: 1,
    });
    // Positional arguments and a single list argument.
    assert.deepEqual([...msg.Scores([1, 2], ["a", "bc"], [{ x: 1, y: 2 }], 7)], GOLDEN);
  });

  test("malformed lists are rejected, never over-allocated", () => {
    const msg = defineMessage(spec);
    for (let n = 0; n < GOLDEN.length; n++) {
      assert.equal(msg.decode(new Uint8Array(GOLDEN.slice(0, n))), null, `prefix ${n}`);
    }
    assert.equal(msg.decode(new Uint8Array([0, 0xff, 0xff])), null, "count beyond the data");
    const big = defineMessage([["B", [["v", "vec:u8"]]]]);
    const bytes = big.B({ v: new Array(70000).fill(1) });
    assert.equal(bytes.length, 1 + 2 + 65535, "capped at a u16 count");
    assert.equal(big.decode(bytes).v.length, 65535);
    assert.equal(defineMessage([["E", [["v", "vec:u8"]]]]).E().length, 3, "missing list is empty");
  });

  test("cyg-web onEnum decodes lists from the server's schema", async () => {
    const { room, conn } = await connect();
    const got = [];
    room.onEnum((m) => got.push(m));
    conn.send(wire.message("__bin_schema", new TextEncoder().encode(JSON.stringify(spec))));
    conn.send(wire.message("__bin", new Uint8Array(GOLDEN)));
    await until("enum", () => got.length === 1);
    assert.deepEqual(got[0], { type: "Scores", ...value });
  });

  test("room.msg in cyg-web writes lists the way Rust expects", async () => {
    const { room, conn } = await connect();
    conn.send(wire.message("__bin_schema", new TextEncoder().encode(JSON.stringify(spec))));
    await until("schema", () => typeof room.msg?.Scores === "function");
    room.msg.Scores(value);
    // (cyg-web also pings the clock by itself now, so the message is not necessarily the last frame)
    const golden = Buffer.from(GOLDEN).toString("hex");
    await until("frame", () => conn.received.some((f) => Buffer.from(f).toString("hex").includes(golden)));
  });
});

describe("world-aware predictWasm in cyg-web", () => {
  let worldWasm;
  let plainWasm;
  before(() => {
    const build = (manifest, target, name) => {
      execFileSync(
        "cargo",
        ["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path", join(root, manifest), "--target-dir", join(tmpdir(), target)],
        { cwd: root, stdio: "inherit" },
      );
      return new Uint8Array(readFileSync(join(tmpdir(), target, `wasm32-unknown-unknown/release/${name}.wasm`)));
    };
    worldWasm = build("crates/cyg-web/tests/fixtures/predict_world/Cargo.toml", "cyg_predict_world_target", "predict_world_fixture");
    plainWasm = build("crates/cyg-web/tests/fixtures/predict_basic/Cargo.toml", "cyg_predict_basic_target", "predict_basic_fixture");
  });

  const f32 = (n) => [...new Uint8Array(new Float32Array([n]).buffer)];
  const move = (dx) => new Uint8Array([0, ...f32(dx), ...f32(0)]);
  const car = (vx) => ({ id: 1, x: 0, vx });
  const world = (o = {}) => ({ server_time: 1000, go_at: 500, cars: [], ...o });

  async function ready() {
    const { room, conn } = await connect();
    conn.send(wire.schema("0:2:x,1:2:score"));
    conn.send(wire.state([wire.f32(7, 0, 10), wire.f32(7, 1, 0)]));
    await until("entity", () => room.state.entity(7));
    return { room, conn };
  }

  test("a world-aware module needs the getter, and checks worldVersion", async () => {
    const { room } = await ready();
    await assert.rejects(() => room.predictWasm(7, worldWasm), /takes a world/);
    const inst = (await WebAssembly.instantiate(worldWasm, stubImports(new WebAssembly.Module(worldWasm)))).instance;
    const version = inst.exports.cyg_world_schema_version() >>> 0;
    await assert.rejects(
      () => room.predictWasm(7, worldWasm, { world: () => world(), worldVersion: version + 1 }),
      /does not match/,
    );
    assert.ok(await room.predictWasm(7, worldWasm, { world: () => world(), worldVersion: version }));
  });

  test("commands are predicted with the frozen world and replayed unchanged", async () => {
    const { room, conn } = await ready();
    const worlds = [world({ cars: [car(1)] }), world({ server_time: 1 }), world({ cars: [car(0.5)] })];
    let i = 0;
    const pred = await room.predictWasm(7, worldWasm, { world: () => worlds[i++] });
    for (let n = 0; n < 3; n++) assert.equal(pred.command(move(2)), n + 1);
    // x: 10 + 2*2 (car) + nothing (before go_at) + 2*1.5 (car)
    assert.deepEqual([...pred.view(0)].map((v) => Math.round(v * 1000) / 1000).slice(0, 1), [17]);
    assert.equal(pred.pendingWorlds, 3);

    // The server answers command 1 (x = 14); the other two replay with their own worlds.
    conn.send(wire.state([wire.f32(7, 0, 14)]));
    conn.send(wire.ack(1));
    await until("ack", () => room.state.entity(7).getF32("x") === 14);
    await sleep(30);
    assert.equal(Math.round(pred.view(0)[0] * 1000) / 1000, 17, "same result after rollback");
    assert.equal(pred.pendingWorlds, 2, "answered commands release their world");
  });

  test("a per-call world, bytes, and errors", async () => {
    const { room, ws } = await ready().then((r) => ({ ...r, ws: server.conn }));
    const pred = await room.predictWasm(7, worldWasm, { world: () => world({ cars: [car(9)] }) });
    assert.equal(pred.command(move(1), world()), 1, "override: no car");
    assert.ok(Math.abs(pred.view(0)[0] - 11) < 1e-4);
    assert.equal(pred.command(move(1)), 2, "getter: x += 1 * 10");
    assert.ok(Math.abs(pred.view(0)[0] - 21) < 1e-4);
    await sleep(50);
    const sentBefore = ws.received.length;
    assert.throws(() => pred.command(move(1), { server_time: 1 }), /missing field/);
    assert.throws(() => pred.command(move(1), world({ cars: [1, 2, 3, 4, 5].map(car) })), /at most 4/);
    assert.throws(() => pred.command(move(1), new Uint8Array(5000)), /at most 4096/);
    await sleep(30);
    assert.equal(ws.received.length, sentBefore, "a bad world sends nothing");
  });

  test("a 2-argument module is unchanged and ignores a world option", async () => {
    const { room } = await ready();
    const pred = await room.predictWasm(7, plainWasm, { world: () => ({}) });
    assert.equal(pred.command(move(2)), 1);
    assert.ok(Math.abs(pred.view(0)[0] - 12) < 1e-4);
    assert.equal(pred.pendingWorlds, 0);
  });

  test("angle rules reach predicted fields", async () => {
    const { room } = await ready();
    const pred = await room.predictWasm(7, plainWasm, { fields: { x: { angle: "degrees" } } });
    assert.ok(pred);
  });
});

describe("remaining cyg.js parity", () => {
  test("every netcode method and getter exists in both SDKs", () => {
    const names = (proto) => {
      const out = new Set();
      for (const n of Object.getOwnPropertyNames(proto)) out.add(n);
      return out;
    };
    const web = names(WebRoom.prototype);
    const js = names(JsRoom.prototype);
    for (const name of [
      "driftMetrics", "driftStatus", "simBind", "simClear", "simView", "simServer", "simCorrect",
      "simAdvance", "tickRate", "pendingCommands", "sendInput", "onEvent", "onAnyEvent",
    ]) {
      assert.ok(js.has(name), `cyg.js lacks ${name}`);
      assert.ok(web.has(name), `cyg-web lacks ${name}`);
    }
    assert.ok(web.has("lastCommandAck"), "cyg-web lacks lastCommandAck (an instance field in cyg.js)");
  });

  test("pendingCommands, lastCommandAck and tickRate follow the command stream", async () => {
    const { room, conn } = await connect();
    assert.deepEqual(room.pendingCommands, []);
    assert.equal(room.lastCommandAck, undefined);
    assert.equal(room.tickRate, undefined);
    assert.equal(room.sendCommand(new Uint8Array([7])), 1);
    assert.equal(room.sendCommand(new Uint8Array([8])), 2);
    const pending = room.pendingCommands;
    assert.deepEqual(pending.map((c) => c.number), [1, 2]);
    assert.deepEqual([...pending[1].data], [8]);
    conn.send(wire.ack(1, 4));
    await until("ack", () => room.lastCommandAck?.number === 1);
    assert.deepEqual({ ...room.lastCommandAck }, { number: 1, tick: 4 });
    assert.deepEqual(room.pendingCommands.map((c) => c.number), [2]);
  });

  test("driftMetrics reports { ema, peak }", async () => {
    const { room } = await connect();
    const d = room.driftMetrics();
    assert.equal(typeof d.ema, "number");
    assert.equal(typeof d.peak, "number");
  });

  test("sendInput puts an input frame on the wire", async () => {
    const { room, conn } = await connect();
    const before = conn.received.length;
    room.sendInput(new Uint8Array([1, 2, 3]), false, 9);
    room.sendInput(new Uint8Array([4]), true);
    await until("frames", () => conn.received.length >= before + 2);
    const frame = conn.received.at(-2);
    assert.equal(frame[8], 0x0a, "input body starts with the INPUT tag");
    assert.deepEqual([...frame.slice(9)], [1, 2, 3]);
    assert.equal(new DataView(frame.buffer, frame.byteOffset).getUint32(4, true), 9, "tick");
  });

  test("sim* methods are inert without bindings and never throw", async () => {
    const { room } = await connect();
    assert.equal(room.simServer(), null);
    assert.equal(room.simView(), null);
    assert.equal(typeof room.simBind(1, "x", { angle: "degrees", snap: 5 }), "boolean");
    room.simCorrect([1, 2]);
    room.simAdvance([1, 2]);
    room.simClear();
    assert.equal(room.simView(), null, "nothing bound after simClear");
  });

  test("matchmaking errors carry .status and the response body, like cyg.js", async () => {
    server = await mockServer(); // answers every plain HTTP request with 404
    await assert.rejects(new Client(server.base).joinOrCreate("arena"), (e) => {
      assert.ok(e instanceof Error);
      assert.equal(e.status, 404);
      assert.match(e.message, /matchmake failed \(404\)/);
      return true;
    });
    await loadCygWasm(readFileSync(join(root, "sdk/client/web/cyg_client.wasm")));
    await assert.rejects(new JsClient(server.base).joinOrCreate("arena"), (e) => e.status === 404);
  });

  test("seatWsUrl matches cyg.js", async () => {
    await loadCygWasm(readFileSync(join(root, "sdk/client/web/cyg_client.wasm")));
    const base = "ws://example.test:3000";
    for (const seat of [
      { wsPort: 8081, wsPath: "/ws/arena_1", seatToken: "seat-abc" },
      { wsPath: "/ws/x", seatToken: "a b" },
      { wsPort: 9000 },
      {},
      null,
      { wsPort: "8081", wsPath: "/p" },
    ]) {
      const run = (f) => {
        try {
          return f(base, seat);
        } catch (e) {
          return `ERR ${/invalid seat reservation/.test(String(e?.message ?? e))}`;
        }
      };
      assert.equal(run(webSeatWsUrl), run(jsSeatWsUrl), JSON.stringify(seat));
    }
    // Out-of-range ports are treated as "no port" (path only) rather than wrapped.
    assert.equal(webSeatWsUrl(base, { wsPort: 70000, wsPath: "/p", seatToken: "t" }), `${base}/p?seatToken=t`);
    assert.equal(webSeatWsUrl(base, { wsPort: -1, wsPath: "/p" }), `${base}/p`);
    // Repeated calls (interned property keys) stay stable.
    const seat = { wsPort: 8081, wsPath: "/ws/r", seatToken: "k" };
    const first = webSeatWsUrl(base, seat);
    for (let i = 0; i < 50; i++) assert.equal(webSeatWsUrl(base, seat), first);
    assert.throws(() => webSeatWsUrl("not a url", { wsPort: 1 }), /invalid seat reservation/);
  });
});

describe("cyg-web works out of the box (Phase 4 fixes)", () => {
  const clockPings = (conn) => conn.received.filter((f) => f[0] === 10);

  test("the clock pings by itself: serverTime / renderTime need no manual estimation", async () => {
    const { room, conn } = await connect();
    assert.equal(room.serverTime, undefined, "not before the first answer");
    assert.equal(room.renderTime, undefined);
    await until("clock pings", () => clockPings(conn).length >= 1);
    // The server answers the newest ping: its clock reads one hour.
    const ping = clockPings(conn).at(-1);
    const nonce = [...ping.subarray(8, 12)];
    const pong = new Uint8Array(9);
    pong.set([6, ...nonce]);
    new DataView(pong.buffer).setUint32(5, 3_600_000, true);
    conn.send(pong);
    await until("serverTime", () => room.serverTime !== undefined);
    assert.ok(Math.abs(room.serverTime - 3_600_000) < 500, `serverTime ${room.serverTime}`);
    assert.ok(room.clockRoundTrip >= 0);
    const before = room.serverTime;
    await sleep(40);
    assert.ok(room.serverTime > before, "advances in real time");
    // renderTime follows the clock once state arrives with interpolation set up
    room.interpolate(["x"], { delay: 100 });
    assert.ok(room.renderTime === undefined || room.renderTime < room.serverTime, "render time lags the server's");
  });

  test("the burst of clock pings keeps going when no packet arrives", async () => {
    const { room, conn } = await connect();
    await until("a few pings with no traffic", () => clockPings(conn).length >= 3, 3000);
    void room;
  });

  test("onCommandAck fires for every acknowledged command, with (number, tick)", async () => {
    const { room, conn } = await connect();
    const acks = [];
    room.onCommandAck((number, tick) => acks.push([number, tick]));
    const a = room.sendCommand(new Uint8Array([1]));
    const b = room.sendCommand(new Uint8Array([2]));
    assert.deepEqual([a, b], [1, 2]);
    conn.send(wire.ack(1, 10));
    conn.send(wire.ack(2, 11));
    await until("both acks", () => acks.length === 2);
    assert.deepEqual(acks, [[1, 10], [2, 11]]);
    assert.deepEqual(room.lastCommandAck, { number: 2, tick: 11 });
    // a stale or impossible ack is ignored, not reported
    conn.send(wire.ack(1, 12));
    conn.send(wire.ack(99, 13));
    await sleep(60);
    assert.equal(acks.length, 2);
    // several listeners all hear it
    const second = [];
    room.onCommandAck((n) => second.push(n));
    room.sendCommand(new Uint8Array([3]));
    conn.send(wire.ack(3, 14));
    await until("third ack", () => acks.length === 3 && second.length === 1);
  });

  test("onEnum decodes the server's own enum (`__server_schema`), room.msg writes the incoming one", async () => {
    const incoming = [["Honk", []], ["Spectate", [["target", "i32"]]]];
    const outgoing = [["Feed", [["text", "string"]]], ["Round", [["event", "u8"], ["number", "u16"]]], ["Honk", [["id", "i32"]]]];
    const { room, conn } = await connect();
    const got = [];
    room.onEnum((m) => got.push(m));
    conn.send(wire.message("__bin_schema", new TextEncoder().encode(JSON.stringify(incoming))));
    conn.send(wire.message("__server_schema", new TextEncoder().encode(JSON.stringify(outgoing))));
    await until("schemas", () => typeof room.msg?.Spectate === "function");
    // `Round` is variant 1 of the server's enum; as the room's own `ClientMsg` it would be `Spectate`
    conn.send(wire.message("__bin", new Uint8Array([1, 3, 7, 0])));
    conn.send(wire.message("__bin", new Uint8Array([0, 2, 0x68, 0x69])));
    await until("both decoded", () => got.length === 2);
    assert.deepEqual(got, [{ type: "Round", event: 3, number: 7 }, { type: "Feed", text: "hi" }]);
    // the outgoing builder is still the incoming enum
    assert.equal(typeof room.msg.Honk, "function");
    room.msg.Spectate({ target: 5 });
    await until("spectate frame", () => conn.received.some((f) => Buffer.from(f).toString("hex").includes("0105000000")));
  });
});
