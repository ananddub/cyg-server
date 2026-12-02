// Run with `node --test sdk/client/web/`. Set CYG_URL to a running server
// (for example http://127.0.0.1:3000) to include the live matchmaking test.
import assert from "node:assert/strict";
import { test } from "node:test";

import { Client, Room, loadCygWasm, seatWsUrl } from "./cyg.js";

const text = new TextEncoder();

function message(kind, payload) {
  const k = text.encode(kind);
  const out = new Uint8Array(3 + k.length + payload.length);
  out.set([2, k.length & 255, k.length >> 8]);
  out.set(k, 3);
  out.set(payload, 3 + k.length);
  return out;
}

test("seat reservation keeps room path and token", async () => {
  await loadCygWasm();
  const url = seatWsUrl("ws://example.test:3000", {
    wsPort: 8081,
    wsPath: "/ws/arena_1",
    seatToken: "seat-abc",
  });
  assert.equal(url, "ws://example.test:8081/ws/arena_1?seatToken=seat-abc");
});

test("packets and events larger than the scratch buffers are handled", async () => {
  const room = await Room.create("r", null);
  const received = [];
  room.onMessage("a".repeat(400), (_value, raw) => received.push(raw.length));
  room.handlePacket(message("a".repeat(400), new Uint8Array(20000).fill(65)));
  assert.deepEqual(received, [20000]);

  const frame = room.core.encodeMsg("big", new Uint8Array(9000));
  assert.equal(frame.length, 8 + 3 + 3 + 9000);
  assert.equal(room.core.encodeInput(new Uint8Array(6000), false, 0).length, 6009); // 8-byte header + the 0x0A input tag + payload
});

test("more than 1024 entities are all listed", async () => {
  await loadCygWasm();
  const room = await Room.create("r", null);
  const ops = [1];
  for (let id = 1; id <= 1500; id++) {
    ops.push(1, id & 255, id >> 8, 0, 0, 0, 3, 1);
  }
  room.handlePacket(new Uint8Array(ops));
  assert.equal(room.state.entities.size, 1500);
});

test("joinOrCreate seats the client in the matched room", { skip: !process.env.CYG_URL }, async () => {
  const base = process.env.CYG_URL;
  const name = `web_${process.pid}`;
  const room = await new Client(base).joinOrCreate(name);
  let listing;
  for (let i = 0; i < 100 && !(listing && listing.clients === 1); i++) {
    await new Promise((r) => setTimeout(r, 20));
    const rooms = await (await fetch(`${base}/matchmake/rooms`)).json();
    listing = rooms.find((r) => r.id === name);
  }
  room.leave();
  assert.equal(listing?.clients, 1);
});

test("predicted spawns, predicted events, drift, reckon, and simReconciler work in Web WASM SDK", async () => {
  await loadCygWasm();
  const room = await Room.create("r", null);

  // 1. PredictedSpawns
  const localId = room.spawnPredict({ kind: 1, token: 77, pos: [0, 0, 0], vel: [10, 0, 0] });
  assert.ok(localId > 0);
  room.tickSpawns(0.5, 50);
  const pos = room.spawnPos(localId);
  assert.ok(pos && Math.abs(pos[0] - 5) < 1e-4);
  assert.equal(room.spawnServerId(localId), null);
  assert.equal(room.confirmSpawn(500, { token: 77 }), localId);
  assert.equal(room.spawnServerId(localId), 500);

  // 2. PredictedEventChannel
  assert.equal(room.predictEvent(3, { key: 99, simBorn: false }), true);
  assert.equal(room.predictEvent(3, { key: 99, simBorn: false }), false); // dedup
  assert.equal(room.hasPredictedEvent(3, 99), true);
  assert.equal(room.confirmEvent(3, 99), true);
  assert.equal(room.hasPredictedEvent(3, 99), false);

  // 3. Drift & SimReconciler
  assert.equal(room.driftStatus(), "matched");
  const metrics = room.driftMetrics();
  assert.deepEqual(metrics, { ema: 0, peak: 0 });
  assert.equal(room.simBind(1, "x"), true);
  assert.equal(room.simView(0.016, 12), null); // no server state yet
  room.simClear();
});

test("room.input Proxy encodes positional and named args from __input_schema, and onLeave returns Unsubscribe", async () => {
  await loadCygWasm();
  const room = await Room.create("r", null);
  assert.equal(room.input.Move, undefined);

  const schemaJson = JSON.stringify([
    ["Move", [["dx", "f32"], ["dy", "f32"]]],
    ["Jump", []],
    ["Shoot", [["target", "i32"]]],
  ]);
  room.handlePacket(message("__input_schema", text.encode(schemaJson)));

  assert.equal(typeof room.input.Move, "function");
  const pos = room.input.Move(1.5, -2.5);
  const named = room.input.Move({ dx: 1.5, dy: -2.5 });
  assert.ok(pos instanceof Uint8Array);
  assert.deepEqual(pos, named);
  assert.deepEqual(room.input.decode(pos), { type: "Move", dx: 1.5, dy: -2.5 });
  assert.deepEqual([...room.input.Jump()], [1]);
  assert.deepEqual(room.input.decode(room.input.Shoot(42)), { type: "Shoot", target: 42 });

  const off = room.onLeave(() => {});
  assert.equal(typeof off, "function");
  off();
});

test("room.predictWasm reads cyg_fields() when options.fields is omitted", async () => {
  await loadCygWasm();
  const room = await Room.create("r", null);
  // Create entity 7 with f32 field "x" = 10.0 via schema + state update
  // Minimal mock WebAssembly.Instance with cyg_fields() returning packed BigInt (ptr=0, len=5 -> '["x"]')
  const mem = new WebAssembly.Memory({ initial: 1 });
  new Uint8Array(mem.buffer, 0, 5).set(text.encode('["x"]'));
  let trap = false;
  const mockInstance = Object.create(WebAssembly.Instance.prototype);
  Object.defineProperty(mockInstance, "exports", {
    value: {
      memory: mem,
      cyg_fields: () => (5n << 32n) | 0n,
      cyg_vals_buf: () => 64,
      cyg_cmd_buf: () => 128,
      cyg_predict_step: (vlen, clen) => {
        if (trap) throw new WebAssembly.RuntimeError("unreachable");
        const vals = new Float32Array(mem.buffer, 64, vlen);
        const cmd = new Uint8Array(mem.buffer, 128, clen);
        if (cmd[0] === 0 && clen >= 5) {
          const dx = new DataView(cmd.buffer, cmd.byteOffset + 1, 4).getFloat32(0, true);
          vals[0] += dx;
        }
      },
    },
  });
  const pred = await room.predictWasm(7, mockInstance);
  assert.ok(pred);
  const cmd = new Uint8Array(5);
  new DataView(cmd.buffer).setFloat32(1, 2.5, true);
  assert.deepEqual(pred._step({ x: 1 }, cmd), { x: 3.5 });
  // A trapping step keeps the state instead of wedging reconciliation.
  trap = true;
  assert.deepEqual(pred._step({ x: 1 }, cmd), { x: 1 });
  assert.ok(room.lastPredictError instanceof WebAssembly.RuntimeError);
  pred.stop();
});

test("room.input Proxy does not leak Object.prototype members", async () => {
  const room = await Room.create("r", null);
  room.handlePacket(message("__input_schema", text.encode('[["Jump",[]]]')));
  assert.equal(room.input.constructor, undefined);
  assert.equal(room.input.toString, undefined);
  assert.equal(room.input.hasOwnProperty, undefined);
  assert.ok("Jump" in room.input);
  assert.ok(!("toString" in room.input));
  assert.deepEqual(Object.keys(room.input).sort(), ["Jump", "decode"]);
});

test("room.state is always defined, keeps Object.prototype clean, and queues early listeners before first snapshot", async () => {
  await loadCygWasm();
  const room = await Room.create("r", null);

  // Always defined and clean of Object.prototype members before first snapshot.
  assert.ok(room.state);
  assert.ok(!("root" in room.state));
  assert.equal(room.state.constructor, undefined);
  assert.equal(room.state.toString, undefined);
  assert.equal(room.state.hasOwnProperty, undefined);
  assert.ok(!("toString" in room.state));
  assert.equal(room.state.players.constructor, undefined);
  assert.equal(room.state.players.toString, undefined);

  // Early listeners queued before first snapshot do not throw and can be unsubscribed before/after.
  const added = [];
  const addedNoExisting = [];
  const removed = [];
  const changed = [];
  const turns = [];
  const cancelled = [];

  const offAdd = room.state.players.onAdd((p, key) => added.push({ key, hp: p.hp }));
  room.state.players.onAdd((p, key) => addedNoExisting.push(key), false);
  room.state.players.onRemove((p, key) => removed.push({ key, hp: p.hp }));
  room.state.players.onChange((p, key) => changed.push({ key, hp: p.hp }));
  const offTurn = room.state.listen("turn", (v) => turns.push(v));
  const offCancelled = room.state.players.onAdd((p) => cancelled.push(p));
  offCancelled();

  // Drive the flush with a stand-in root: the wire-level path is covered by the e2e tests.
  const { MapView } = await import("./cyg.js");
  const players = new MapView();
  const p1 = { hp: 100 };
  players.set("p1", p1);
  const listeners = [];
  const mockRoot = {
    id: 1,
    turn: 7,
    players,
    listen(field, cb, immediate = true) {
      listeners.push({ field, cb });
      if (immediate && this[field] !== undefined) cb(this[field], undefined);
      return () => {
        const idx = listeners.findIndex((l) => l.cb === cb);
        if (idx >= 0) listeners.splice(idx, 1);
      };
    },
    onChange() {
      return () => {};
    },
  };
  room._root = mockRoot;
  room._flushPendingStateListeners();

  assert.deepEqual(added, [{ key: "p1", hp: 100 }]);
  assert.deepEqual(addedNoExisting, []);
  assert.deepEqual(turns, [7]);
  assert.deepEqual(cancelled, []);
  assert.equal(room.state.turn, 7);
  assert.equal(room.state.players, players);
  assert.equal(room.state.root, undefined);
  assert.ok(!("root" in room.state));
  assert.ok(!Object.keys(room.state).includes("root"));
  assert.ok("turn" in room.state);
  assert.ok("players" in room.state);

  // Subsequent MapView events fire through the attached listeners; unsubscribe works.
  const p2 = { hp: 50 };
  players.set("p2", p2);
  players._add.emit(p2, "p2");
  assert.deepEqual(addedNoExisting, ["p2"]);
  assert.equal(added.length, 2);

  players._change.emit(p2, "p2");
  assert.deepEqual(changed, [{ key: "p2", hp: 50 }]);

  players._remove.emit(p1, "p1");
  assert.deepEqual(removed, [{ key: "p1", hp: 100 }]);

  offAdd();
  players._add.emit({ hp: 10 }, "p3");
  assert.equal(added.length, 2);

  offTurn();
  assert.equal(listeners.length, 0);
});

test("cyg.d.ts Room<S> and RoomState<S> enforce typed state and reject invalid fields", async (t) => {
  const { spawnSync } = await import("node:child_process");
  const { existsSync, mkdtempSync, rmSync, writeFileSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const { fileURLToPath } = await import("node:url");

  // The project's own TypeScript (`npm install` in sdk/client/web), else a `tsc` on PATH.
  const local = fileURLToPath(new URL("./node_modules/.bin/tsc", import.meta.url));
  const tsc = existsSync(local)
    ? local
    : spawnSync("tsc", ["--version"]).status === 0
      ? "tsc"
      : null;
  if (!tsc) {
    t.skip("tsc not available: run `npm install` in sdk/client/web");
    return;
  }

  const dtsPath = fileURLToPath(new URL("./cyg.d.ts", import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), "cyg-dts-check-"));
  try {
    // node16 resolution: the checked files are ES modules, like the package's `"type": "module"`.
    writeFileSync(join(dir, "package.json"), '{"type":"module"}');
    const goodFile = join(dir, "good.ts");
    writeFileSync(
      goodFile,
      `import { Client, MapView, ArrayView } from ${JSON.stringify(dtsPath.replace(/\.d\.ts$/, ".js"))};
interface Player { hp: number; name: string; }
interface GameState { players: MapView<Player>; log: ArrayView<string>; turn: number; }

async function testTyped(client: Client) {
  const room = await client.joinOrCreate<GameState>("game");
  room.state.players.onAdd((p) => {
    const hp: number = p.hp;
    const name: string = p.name;
    p.listen("hp", (v) => { const n: number = v; void n; });
    void hp;
    void name;
  });
  room.state.listen("turn", (v) => { const n: number = v; void n; });
  const r2 = await client.joinOrCreate("game");
  r2.state.players.onAdd((p: any) => p.hpp);
}
void testTyped;
`
    );
    const good = spawnSync(
      tsc,
      ["--target", "es2022", "--module", "node16", "--moduleResolution", "node16", "--strict", "--noEmit", goodFile],
      { encoding: "utf8" }
    );
    assert.equal(good.status, 0, `tsc rejected valid typed usage:\n${good.stdout}${good.stderr}`);

    const badFile = join(dir, "bad.ts");
    writeFileSync(
      badFile,
      `import { Client, MapView } from ${JSON.stringify(dtsPath.replace(/\.d\.ts$/, ".js"))};
interface Player { hp: number; }
interface GameState { players: MapView<Player>; turn: number; }

async function testBad(client: Client) {
  const room = await client.joinOrCreate<GameState>("game");
  room.state.players.onAdd((p) => p.hpp);
  room.state.listen("badField", () => {});
  void room.state.root;
}
void testBad;
`
    );
    const res = spawnSync(
      tsc,
      ["--target", "es2022", "--module", "node16", "--moduleResolution", "node16", "--strict", "--noEmit", badFile],
      { encoding: "utf8" }
    );
    assert.notEqual(res.status, 0, "expected tsc to reject invalid state field access");
    assert.match(res.stdout + res.stderr, /Property 'hpp' does not exist/);
    assert.match(res.stdout + res.stderr, /not assignable to parameter of type '"players" \| "turn"'/);
    assert.match(res.stdout + res.stderr, /Property 'root' does not exist/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("room.state deferred listeners: nested paths, cancel before first snapshot, thenable safety", async () => {
  await loadCygWasm();
  const { MapView } = await import("./cyg.js");
  const room = await Room.create("r", null);

  // `await room.state` must not hang or unwrap: the Proxy is not a thenable.
  assert.equal(await room.state, room.state);
  assert.equal(room.state.then, undefined);
  assert.equal(room.state.a.then, undefined);
  assert.equal(await room.state.a.b, room.state.a.b);
  assert.equal(room.state.a, room.state.a, "pending children are cached");
  assert.equal(room.state.__proto__, undefined);

  const got = [];
  const offA = room.state.a.b.onAdd((v, k) => got.push(["A", k]));
  room.state.a.b.onAdd((v, k) => got.push(["B", k]));
  offA();
  offA(); // idempotent

  const inner = new MapView();
  inner.set("k", 1);
  room._root = {
    id: 1,
    a: { b: inner },
    listen: () => () => {},
    onChange: () => () => {},
  };
  room._flushPendingStateListeners();
  assert.deepEqual(got, [["B", "k"]]);

  // Unsubscribing after the flush detaches the real listener.
  inner.set("k2", 2);
  inner._add.emit(2, "k2");
  assert.deepEqual(got, [["B", "k"], ["B", "k2"]]);

  // A listener whose collection is not in the snapshot yet stays queued, and can still be cancelled.
  const late = [];
  room._root = { id: 1, listen: () => () => {}, onChange: () => () => {} };
  const offLate = room._queueStateListener(["later"], "onAdd", [(v) => late.push(v), true]);
  room._flushPendingStateListeners();
  assert.equal(room._pendingStateListeners.length, 1);
  offLate();
  room._flushPendingStateListeners();
  assert.equal(room._pendingStateListeners.length, 0);
  assert.deepEqual(late, []);
});

test("room.state.root is not exposed unless a state field itself is named root", async () => {
  await loadCygWasm();
  const roomWithoutRootField = await Room.create("r1", null);
  roomWithoutRootField._root = { id: 1, turn: 3, listen: () => () => {}, onChange: () => () => {} };
  assert.equal(roomWithoutRootField.state.root, undefined);
  assert.ok(!("root" in roomWithoutRootField.state));
  assert.ok(!Object.keys(roomWithoutRootField.state).includes("root"));

  const roomWithRootField = await Room.create("r2", null);
  roomWithRootField._root = {
    id: 1,
    root: "custom-root-value",
    listen: () => () => {},
    onChange: () => () => {},
  };
  assert.equal(roomWithRootField.state.root, "custom-root-value");
  assert.ok("root" in roomWithRootField.state);
  assert.ok(Object.keys(roomWithRootField.state).includes("root"));
});

test("cyg.js decodes i64, u64, f64, Vec2, and Vec3 state fields", async () => {
  await loadCygWasm();
  const room = await Room.create("types", null);

  // Build a SCHEMA frame with fields: big_i(6), big_u(7), precise(8), p2(9), p3(10)
  const schemaText = "1:6:big_i,2:7:big_u,3:8:precise,4:9:p2,5:10:p3";
  const schemaBytes = new TextEncoder().encode(schemaText);
  const schemaPkt = new Uint8Array(1 + schemaBytes.length);
  schemaPkt[0] = 0x04; // TAG_SCHEMA
  schemaPkt.set(schemaBytes, 1);
  room.handlePacket(schemaPkt);

  // Build a STATE frame: [0x01][OP_UPSERT(1)][entity=1 i32][field u8][kind u8][value]...
  const buf = new ArrayBuffer(128);
  const view = new DataView(buf);
  const u8 = new Uint8Array(buf);
  let p = 0;
  u8[p++] = 0x01; // TAG_STATE
  const upsert = (field, kind, write) => {
    u8[p++] = 1; // OP_UPSERT
    view.setInt32(p, 1, true); p += 4;
    u8[p++] = field;
    u8[p++] = kind;
    write();
  };
  upsert(1, 6, () => { view.setBigInt64(p, -9000000000n, true); p += 8; });
  upsert(2, 7, () => { view.setBigUint64(p, 18000000000n, true); p += 8; });
  upsert(3, 8, () => { view.setFloat64(p, 3.141592653589793, true); p += 8; });
  upsert(4, 9, () => { view.setFloat32(p, 1.5, true); p += 4; view.setFloat32(p, -2.5, true); p += 4; });
  upsert(5, 10, () => { view.setFloat32(p, 1.0, true); p += 4; view.setFloat32(p, 2.0, true); p += 4; view.setFloat32(p, 3.0, true); p += 4; });

  room.handlePacket(u8.subarray(0, p));
  const ent = room.state.entities.get(1);
  assert.ok(ent);
  assert.equal(ent.big_i, -9000000000);
  assert.equal(ent.big_u, 18000000000);
  assert.equal(ent.precise, 3.141592653589793);
  assert.deepEqual(ent.p2, { x: 1.5, y: -2.5 });
  assert.deepEqual(ent.p3, { x: 1.0, y: 2.0, z: 3.0 });
});
