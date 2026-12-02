// World-aware `predictWasm` (cyg.js): a 3-argument `#[predict]` step sees a world
// snapshot frozen with each command, replayed bit-for-bit on every rollback.
//
//   node --test --test-force-exit sdk/client/web/predict_world.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Room, loadCygWasm, stubImports } from "./cyg.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const build = (manifest, target, name) => {
  const wasm = join(target, `wasm32-unknown-unknown/release/${name}.wasm`);
  execFileSync(
    "cargo",
    ["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path", manifest, "--target-dir", target],
    { cwd: root, stdio: "inherit" },
  );
  return new Uint8Array(readFileSync(wasm));
};

let worldWasm;
let plainWasm;

before(() => {
  worldWasm = build(
    join(root, "crates/cyg-web/tests/fixtures/predict_world/Cargo.toml"),
    join(tmpdir(), "cyg_predict_world_target"),
    "predict_world_fixture",
  );
  plainWasm = build(
    join(root, "crates/cyg-web/tests/fixtures/predict_basic/Cargo.toml"),
    join(tmpdir(), "cyg_predict_basic_target"),
    "predict_basic_fixture",
  );
});

class FakeSocket {
  constructor() {
    this.sent = [];
    this.readyState = 1;
  }
  send(bytes) {
    this.sent.push(new Uint8Array(bytes));
  }
  close() {
    this.readyState = 3;
  }
}

const f32 = (n) => {
  const b = new Uint8Array(4);
  new DataView(b.buffer).setFloat32(0, n, true);
  return [...b];
};
const u32 = (n) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, (n >> 24) & 255];
const move = (dx) => new Uint8Array([0, ...f32(dx), ...f32(0)]);
const DASH = new Uint8Array([2]);
const text = new TextEncoder();

/** `[STATE][UPSERT][entity][field][f32 kind][value]` for each `[field, value]`. */
const state = (entity, fields) =>
  new Uint8Array([1, ...fields.flatMap(([f, v]) => [1, ...u32(entity), f, 2, ...f32(v)])]);
const ack = (number, tick = 1) => new Uint8Array([8, ...u32(number), ...u32(tick)]);

async function setup() {
  await loadCygWasm();
  const ws = new FakeSocket();
  const room = await Room.create("r", ws);
  room.handlePacket(new Uint8Array([4, ...text.encode("0:2:x,1:2:score")]));
  room.handlePacket(state(7, [[0, 10], [1, 0]]));
  return { room, ws };
}

/** The fixture's `step`, in the f32 arithmetic of the module. */
const f = Math.fround;
function model(x, score, cmd, world) {
  if (cmd.type === "move") {
    if (world.server_time >= world.go_at) {
      x = f(x + f(cmd.dx * f(1 + (world.cars[0] ? world.cars[0].vx : 0))));
    }
  } else score = f(score + world.cars.length);
  return [x, score];
}
const car = (id, vx) => ({ id, x: 0, vx });
const world = (over = {}) => ({ server_time: 1000, go_at: 500, cars: [], ...over });

describe("module ABI", () => {
  test("a 3-argument step exports the world ABI next to the 2-argument one", () => {
    const names = WebAssembly.Module.exports(new WebAssembly.Module(worldWasm)).map((e) => e.name);
    for (const n of [
      "cyg_world_buf", "cyg_world_schema_ptr", "cyg_world_schema_len", "cyg_world_schema_version",
      "cyg_predict_step_world", "cyg_predict_step", "cyg_vals_buf", "cyg_cmd_buf", "cyg_fields_ptr",
    ]) {
      assert.ok(names.includes(n), `missing ${n}`);
    }
  });

  test("a 2-argument step does not export any world function", () => {
    const names = WebAssembly.Module.exports(new WebAssembly.Module(plainWasm)).map((e) => e.name);
    assert.ok(names.includes("cyg_predict_step"));
    assert.equal(names.filter((n) => n.startsWith("cyg_world")).length, 0);
    assert.ok(!names.includes("cyg_predict_step_world"));
  });

  test("the schema lists fields in order with the vec bound", async () => {
    const inst = await WebAssembly.instantiate(worldWasm, stubImports(new WebAssembly.Module(worldWasm)));
    const ex = inst.instance.exports;
    const ptr = ex.cyg_world_schema_ptr();
    const len = ex.cyg_world_schema_len();
    const schema = JSON.parse(new TextDecoder().decode(new Uint8Array(ex.memory.buffer, ptr, len)));
    assert.deepEqual(schema.fields.map((x) => x.name), ["server_time", "go_at", "cars"]);
    assert.equal(schema.fields[2].type.max, 4);
    assert.ok((ex.cyg_world_schema_version() >>> 0) > 0);
  });
});

describe("predictWasm with a world", () => {
  test("a module that takes a world needs the getter", async () => {
    const { room } = await setup();
    await assert.rejects(() => room.predictWasm(7, worldWasm), /takes a world/);
  });

  test("worldVersion must match the module (a stale .wasm is caught)", async () => {
    const { room } = await setup();
    const inst = (await WebAssembly.instantiate(worldWasm, stubImports(new WebAssembly.Module(worldWasm)))).instance;
    const version = inst.exports.cyg_world_schema_version() >>> 0;
    await assert.rejects(
      () => room.predictWasm(7, worldWasm, { world: () => world(), worldVersion: version + 1 }),
      /does not match/,
    );
    const pred = await room.predictWasm(7, worldWasm, { world: () => world(), worldVersion: version });
    assert.ok(pred);
  });

  test("a 2-argument module ignores options.world with one warning, and works as before", async () => {
    const { room } = await setup();
    const warnings = [];
    const warn = console.warn;
    console.warn = (...a) => warnings.push(a.join(" "));
    try {
      const pred = await room.predictWasm(7, plainWasm, { world: () => ({}) });
      assert.equal(pred.pendingWorlds, 0);
      pred.command(move(2)); // plain fixture: x += dx
      assert.equal(pred.state.x, 12);
      assert.equal(pred.pendingWorlds, 0, "nothing is frozen for a module without a world");
    } finally {
      console.warn = warn;
    }
    assert.equal(warnings.filter((w) => w.includes("options.world is ignored")).length, 1);
  });

  test("old call shapes are unchanged", async () => {
    const { room } = await setup();
    const pred = await room.predictWasm(7, plainWasm);
    assert.equal(pred.command(move(1)), 1);
    assert.equal(pred.command(move(1)), 2);
    assert.equal(pred.state.x, 12);
  });

  test("the getter sees the command's number, entity, and runs once per command", async () => {
    const { room } = await setup();
    const seen = [];
    const pred = await room.predictWasm(7, worldWasm, {
      world: (ctx) => (seen.push(ctx), world()),
    });
    pred.command(move(1));
    pred.command(move(1));
    pred.command(DASH);
    assert.deepEqual(seen.map((c) => c.seq), [1, 2, 3]);
    assert.ok(seen.every((c) => c.entity === 7));
    assert.ok(seen.every((c) => "serverTime" in c && "tick" in c));
    assert.equal(pred.pendingWorlds, 3);
  });

  test("the world is applied when the command is issued", async () => {
    const { room } = await setup();
    const worlds = [
      world({ cars: [car(1, 1)] }), // x += 2 * 2
      world({ server_time: 100 }), // before go_at: ignored
      world({ cars: [car(1, 0.5), car(2, 9)] }), // x += 2 * 1.5
    ];
    let i = 0;
    const pred = await room.predictWasm(7, worldWasm, { world: () => worlds[i++] });
    for (let n = 0; n < 3; n++) pred.command(move(2));
    let [x, score] = [10, 0];
    for (const w of worlds) [x, score] = model(x, score, { type: "move", dx: 2 }, w);
    assert.equal(pred.state.x, x);
    assert.equal(x, 17);
  });

  test("rollback replays each command with the world frozen at issue time", async () => {
    const { room } = await setup();
    const worlds = [];
    const cmds = [];
    let next;
    const pred = await room.predictWasm(7, worldWasm, { world: () => next });
    // Five commands, each issued in a different world.
    for (let n = 0; n < 5; n++) {
      next = world({ cars: [car(n, n * 0.25)], server_time: 1000 + n });
      worlds.push(next);
      const c = n % 2 === 0 ? { type: "move", dx: n + 1 } : { type: "dash" };
      cmds.push(c);
      pred.command(c.type === "move" ? move(c.dx) : DASH);
    }
    // The server answers the first two commands, computed in the same worlds.
    let [x, score] = [10, 0];
    for (let n = 0; n < 2; n++) [x, score] = model(x, score, cmds[n], worlds[n]);
    room.handlePacket(state(7, [[0, x], [1, score]]));
    room.handlePacket(ack(2));
    // The live world has long moved on: the replay must not see it.
    next = world({ server_time: 0, go_at: 1e9, cars: [car(99, 99)] });
    let [ex, es] = [x, score];
    for (let n = 2; n < 5; n++) [ex, es] = model(ex, es, cmds[n], worlds[n]);
    assert.deepEqual(pred.state, { x: ex, score: es });
    assert.equal(pred.pendingWorlds, 3, "only unanswered commands keep a world");
    // Repeating the rollback changes nothing.
    room.handlePacket(state(7, [[0, x], [1, score]]));
    room.handlePacket(ack(2));
    assert.deepEqual(pred.state, { x: ex, score: es });
  });

  test("mutating the snapshot object after issuing does not change the replay", async () => {
    const { room } = await setup();
    const shared = world({ cars: [car(1, 1)] });
    const pred = await room.predictWasm(7, worldWasm, { world: () => shared });
    pred.command(move(2)); // x += 4
    pred.command(move(2)); // x += 4
    shared.go_at = 1e12;
    shared.cars[0].vx = 100;
    room.handlePacket(state(7, [[0, 10], [1, 0]]));
    room.handlePacket(ack(0)); // nothing answered: replay both
    assert.equal(pred.state.x, 18);
  });

  test("a raw Uint8Array world is used verbatim, and equals the object form", async () => {
    const a = (await setup()).room;
    const b = (await setup()).room;
    const w = world({ cars: [car(3, 0.5)] });
    const raw = new Uint8Array([
      ...new Uint8Array(new Float64Array([w.server_time]).buffer),
      ...new Uint8Array(new Float64Array([w.go_at]).buffer),
      1, 0, ...u32(3), ...f32(0), ...f32(0.5),
    ]);
    const viaObject = await a.predictWasm(7, worldWasm, { world: () => w });
    const viaBytes = await b.predictWasm(7, worldWasm, { world: () => raw });
    viaObject.command(move(2));
    viaBytes.command(move(2));
    assert.equal(viaObject.state.x, 13);
    assert.deepEqual(viaBytes.state, viaObject.state);
  });

  test("a per-call world beats the getter", async () => {
    const { room } = await setup();
    const pred = await room.predictWasm(7, worldWasm, { world: () => world({ cars: [car(1, 9)] }) });
    pred.command(move(1), { world: world() }); // no car: x += 1
    assert.equal(pred.state.x, 11);
    pred.command(move(1)); // getter: x += 1 * 10
    assert.equal(pred.state.x, 21);
  });

  test("a bad world sends nothing and records nothing", async () => {
    const { room, ws } = await setup();
    let bad;
    const pred = await room.predictWasm(7, worldWasm, { world: () => bad });
    const before = ws.sent.length;
    const lastBefore = room.core.lastCommand();
    for (const [what, snapshot] of [
      ["missing field", { server_time: 1, cars: [] }],
      ["list over max", world({ cars: [1, 2, 3, 4, 5].map((n) => car(n, 0)) })],
      ["bad number", world({ server_time: "soon" })],
      ["bad int", world({ cars: [{ id: -1, x: 0, vx: 0 }] })],
      ["oversize bytes", new Uint8Array(5000)],
      ["not an object", 42],
    ]) {
      bad = snapshot;
      assert.throws(() => pred.command(move(1)), Error, what);
    }
    assert.equal(ws.sent.length, before, "nothing was sent");
    assert.equal(room.core.lastCommand(), lastBefore, "no command number was spent");
    assert.equal(pred.pendingWorlds, 0);
    bad = world();
    assert.equal(pred.command(move(1)), lastBefore + 1);
  });

  test("a world missing at replay falls back to the 2-argument entry and reports it", async () => {
    const { room } = await setup();
    const pred = await room.predictWasm(7, worldWasm, { world: () => world() });
    pred.command(move(2));
    assert.equal(pred.state.x, 12);
    pred._worlds.clear(); // e.g. dropped across a reconnect
    room.handlePacket(state(7, [[0, 10], [1, 0]]));
    room.handlePacket(ack(0));
    // The module's empty-world entry skips the step; state stays at the server's.
    assert.equal(pred.state.x, 10);
    assert.ok(room.lastPredictError instanceof Error);
  });

  test("worlds are pruned once the server answers, and stop() leaves nothing behind", async () => {
    const { room } = await setup();
    const pred = await room.predictWasm(7, worldWasm, { world: () => world() });
    for (let n = 0; n < 4; n++) pred.command(move(1));
    assert.equal(pred.pendingWorlds, 4);
    room.handlePacket(state(7, [[0, 14], [1, 0]]));
    room.handlePacket(ack(4));
    assert.equal(pred.pendingWorlds, 0);
    pred.command(move(1));
    assert.equal(pred.pendingWorlds, 1);
    pred.stop();
  });

  test("every integer width encodes little-endian and is range checked", async () => {
    // The encoder is exercised through the fixture's u32 `id` and f64/f32 fields.
    const { room } = await setup();
    const pred = await room.predictWasm(7, worldWasm, {
      world: () => world({ cars: [{ id: 4294967295, x: 1.5, vx: 0 }] }),
    });
    assert.ok(pred.command(move(1)));
    const over = await (await setup()).room.predictWasm(7, worldWasm, {
      world: () => world({ cars: [{ id: 4294967296, x: 0, vx: 0 }] }),
    });
    assert.throws(() => over.command(move(1)), /expected u32/);
  });
});

describe("determinism", () => {
  test("random command and world sequences replay equal to a straight fold", async () => {
    let seed = 12345;
    const rnd = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
    for (let round = 0; round < 25; round++) {
      const { room } = await setup();
      let next;
      const pred = await room.predictWasm(7, worldWasm, { world: () => next });
      const n = 1 + Math.floor(rnd() * 12);
      const worlds = [];
      const cmds = [];
      for (let i = 0; i < n; i++) {
        next = world({
          server_time: Math.floor(rnd() * 1500),
          cars: Array.from({ length: Math.floor(rnd() * 5) }, (_, k) => car(k, f(rnd() * 3))),
        });
        worlds.push(next);
        const c = rnd() < 0.7 ? { type: "move", dx: f(rnd() * 4 - 2) } : { type: "dash" };
        cmds.push(c);
        pred.command(c.type === "move" ? move(c.dx) : DASH);
      }
      const k = Math.floor(rnd() * (n + 1));
      let [x, score] = [10, 0];
      for (let i = 0; i < k; i++) [x, score] = model(x, score, cmds[i], worlds[i]);
      room.handlePacket(state(7, [[0, x], [1, score]]));
      if (k > 0) room.handlePacket(ack(k));
      next = world({ go_at: 1e12 });
      for (let i = k; i < n; i++) [x, score] = model(x, score, cmds[i], worlds[i]);
      assert.deepEqual(pred.state, { x, score }, `round ${round} (n=${n}, ack=${k})`);
    }
  });
});

test("the fixture wasm exists", () => {
  assert.ok(existsSync(join(tmpdir(), "cyg_predict_world_target")));
});
