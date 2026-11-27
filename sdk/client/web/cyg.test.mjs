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
  assert.equal(room.core.encodeInput(new Uint8Array(6000), false, 0).length, 6008);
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
