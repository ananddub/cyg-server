// Full game-flow E2E matrix: every user journey over the HTTP + WebSocket planes
// against a real server and the Rust guest room.
//
//   cargo build -p cyg-server
//   node --test sdk/client/web/flows_e2e.test.mjs
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createTcpServer, createServer as createHttpServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Client, defineInput, defineMessage } from "./cyg.js";
import initCygWeb, { Client as WebClient } from "./pkg/cyg_web.js";

const Input = defineInput({
  Move: [["dx", "f32"], ["dy", "f32"]],
  Jump: [],
  Shoot: [["target", "i32"]],
});

const root = fileURLToPath(new URL("../../../", import.meta.url));
const binary = join(root, "target/debug/cyg-server");
const guestManifest = join(root, "crates/engine-wasm/tests/fixtures/rust_guest/Cargo.toml");
const guestTarget = join(tmpdir(), "cyg_rust_guest_target");
const guestWasm = join(guestTarget, "wasm32-unknown-unknown/release/rust_guest.wasm");
const cygWebWasm = join(root, "sdk/client/web/pkg/cyg_web_bg.wasm");
const predictManifest = join(root, "crates/cyg-web/tests/fixtures/predict_basic/Cargo.toml");
const predictTarget = join(tmpdir(), "cyg_predict_basic_target");
const predictWasm = join(predictTarget, "wasm32-unknown-unknown/release/predict_basic_fixture.wasm");
const worldManifest = join(root, "crates/cyg-web/tests/fixtures/predict_world/Cargo.toml");
const worldTarget = join(tmpdir(), "cyg_predict_world_target");
const worldWasm = join(worldTarget, "wasm32-unknown-unknown/release/predict_world_fixture.wasm");

const missing = !existsSync(binary) ? "build the server first: cargo build -p cyg-server" : false;

const JWT_SECRET = "flows-e2e-jwt-secret-0123456789ab";
const b64url = (buf) => Buffer.from(buf).toString("base64url");

/** A minimal HS256 JWT with the claims the fixture reads. */
function signJwt(claims) {
  const head = b64url(JSON.stringify({ alg: "HS256", typ: "JWT" }));
  const body = b64url(JSON.stringify(claims));
  const sig = createHmac("sha256", JWT_SECRET).update(`${head}.${body}`).digest("base64url");
  return `${head}.${body}.${sig}`;
}

const tryListen = (port) =>
  new Promise((resolve) => {
    const probe = createTcpServer();
    probe.once("error", () => resolve(null));
    probe.listen(port, "127.0.0.1", () => {
      const bound = probe.address().port;
      probe.close(() => resolve(bound));
    });
  });

async function freePorts() {
  for (;;) {
    const port = await tryListen(0);
    const webPort = await tryListen(0);
    if (port < 65535 && webPort !== port && webPort !== port + 1 && (await tryListen(port + 1))) {
      return [port, webPort];
    }
  }
}

async function until(what, check, timeout = 5000) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Taps raw server->client frames without disturbing the SDK. */
function tapFrames(room) {
  const seen = [];
  room.ws.addEventListener("message", (ev) => seen.push(new Uint8Array(ev.data)));
  return seen;
}

/**
 * Spawns a server with a config; returns { base, gamePort, server, scratch }.
 * The guest wasm must already be built.
 */
async function spawnServer(extraConfig = "", logLevel = "warn") {
  const scratch = mkdtempSync(join(tmpdir(), "cyg-flows-e2e-"));
  const [port, webPort] = await freePorts();
  const config = join(scratch, "config.toml");
  writeFileSync(config, `
[auth]
jwt_secret = "${JWT_SECRET}"

[rooms.game]
max_clients = 4

[rooms.queue]
max_clients = 2

[rooms.queue.options]
match_room = "game"
${extraConfig}
`);
  const server = spawn(
    binary,
    ["--config", config, "--port", String(port), "--web-port", String(webPort), "--wasm", guestWasm, "--log-level", logLevel],
    { stdio: ["ignore", "inherit", "inherit"] }
  );
  const base = `http://127.0.0.1:${webPort}`;
  const deadline = Date.now() + 10_000;
  while (!(await fetch(`${base}/readyz`).then((r) => r.ok, () => false))) {
    if (Date.now() > deadline || server.exitCode !== null) throw new Error("cyg-server did not start");
    await new Promise((r) => setTimeout(r, 50));
  }
  return { base, gamePort: port, server, scratch };
}

async function stopServer(server, scratch) {
  if (server && server.exitCode === null) {
    const exited = new Promise((r) => server.once("exit", r));
    server.kill("SIGTERM");
    await exited;
  }
  if (scratch) rmSync(scratch, { recursive: true, force: true });
}

describe("Game flow matrix: rust_guest + engine-server + cyg.js", { skip: missing }, () => {
  let server;
  let scratch;
  let base;
  let gamePort;
  const openRooms = [];

  before(async () => {
    execFileSync(
      "cargo",
      [
        "build", "--release", "--target", "wasm32-unknown-unknown",
        "--manifest-path", guestManifest, "--target-dir", guestTarget,
      ],
      { cwd: root, stdio: "inherit" }
    );
    ({ base, gamePort, server, scratch } = await spawnServer("[lifecycle]\nreap_idle_secs = 2\n"));
  });

  after(async () => {
    for (const r of openRooms.splice(0)) r.leave();
    await stopServer(server, scratch);
  });

  const track = (room) => {
    openRooms.push(room);
    return room;
  };

  test("matchmake HTTP surface: reservation fields, rooms list, consume, health, metrics", async () => {
    const seat = await fetch(`${base}/matchmake/joinOrCreate/game`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    }).then((r) => r.json());
    for (const field of ["room", "roomId", "roomType", "wsPort", "udpPort", "wsPath", "seatToken", "udpCredential", "expiresMs"]) {
      assert.ok(seat[field] !== undefined, `reservation missing ${field}`);
    }
    assert.equal(seat.roomType, "game");
    assert.equal(seat.wsPath, `/ws/${seat.room}`);

    const rooms = await fetch(`${base}/matchmake/rooms`).then((r) => r.json());
    assert.ok(Array.isArray(rooms) && rooms.some((r) => r.id === seat.roomId), "room listed");

    assert.ok((await fetch(`${base}/readyz`)).ok);
    const metrics = await fetch(`${base}/metrics`);
    assert.ok(metrics.ok && (await metrics.text()).length > 0);

    // A seat ticket binds to exactly one consume: the first works, the second is spent.
    const fresh = await fetch(`${base}/matchmake/create/game`, { method: "POST", body: "{}" }).then((r) => r.json());
    const first = await fetch(`${base}/matchmake/consume/${fresh.seatToken}`, { method: "POST" });
    assert.ok(first.ok, `first consume failed: ${first.status}`);
    const second = await fetch(`${base}/matchmake/consume/${fresh.seatToken}`, { method: "POST" });
    assert.ok(!second.ok, `spent token still consumable: ${second.status}`);
  });

  test("join refusal matrix: auth refusal, bad token, wrong path burns the reservation", async () => {
    const client = new Client(base);

    // The room's on_auth refuses the name "forbidden".
    await assert.rejects(() => client.joinOrCreate("game", { name: "forbidden" }));

    // The WS upgrade completes before admission, so a rejection shows up as an
    // early close, not a failed handshake.
    const badToken = await new Promise((resolve) => {
      const ws = new WebSocket(`ws://127.0.0.1:${gamePort + 1}/ws/game?seatToken=garbage-token`);
      const outcome = { open: false, closeCode: null };
      ws.addEventListener("open", () => (outcome.open = true));
      ws.addEventListener("close", (ev) => {
        outcome.closeCode = ev.code;
        resolve(outcome);
      });
      setTimeout(() => resolve(outcome), 800);
    });
    assert.ok(badToken.closeCode !== null, "OBSERVED: bad token is closed (not left hanging)");
    assert.equal(badToken.closeCode, 1006, "OBSERVED: invalid token closes with abnormal 1006, no explicit reason");

    // A valid ticket presented on the wrong room path is refused AND the
    // reservation is released (OBSERVED: the right path then fails too).
    const seat = await fetch(`${base}/matchmake/create/game`, { method: "POST", body: "{}" }).then((r) => r.json());
    const wrongRoom = await new Promise((resolve) => {
      const ws = new WebSocket(`ws://127.0.0.1:${gamePort + 1}/ws/nope?seatToken=${seat.seatToken}`);
      const outcome = { open: false, closeCode: null };
      ws.addEventListener("open", () => (outcome.open = true));
      ws.addEventListener("close", (ev) => {
        outcome.closeCode = ev.code;
        resolve(outcome);
      });
      setTimeout(() => resolve(outcome), 800);
    });
    // The transport upgrade completes before admission, so `open` always fires;
    // admission failure shows up as a prompt close (observed 1006).
    assert.ok(wrongRoom.closeCode !== null, "wrong-path token was neither admitted nor closed");

    const rightPath = await new Promise((resolve) => {
      const ws = new WebSocket(`ws://127.0.0.1:${gamePort + 1}${seat.wsPath}?seatToken=${seat.seatToken}`);
      const outcome = { open: false, gotJoined: false };
      ws.addEventListener("open", () => (outcome.open = true));
      ws.addEventListener("message", (ev) => {
        if (new Uint8Array(ev.data)[0] === 0x07) outcome.gotJoined = true;
      });
      ws.addEventListener("close", () => resolve(outcome));
      setTimeout(() => resolve(outcome), 1500);
    });
    assert.ok(!rightPath.gotJoined, "released reservation must not admit the right path afterwards");

    // Refusals do not wedge the room: fresh joins still work.
    track(await client.joinOrCreate("game", { name: "after-refusals" }));
  });

  test("join lifecycle over raw WS: JOINED, schema, snapshot, SYNC_END order", async () => {
    const seat = await fetch(`${base}/matchmake/create/game`, { method: "POST", body: "{}" }).then((r) => r.json());
    const ws = new WebSocket(`ws://127.0.0.1:${gamePort + 1}${seat.wsPath}?seatToken=${seat.seatToken}`);
    ws.binaryType = "arraybuffer";
    const tags = [];
    ws.addEventListener("message", (ev) => tags.push(new Uint8Array(ev.data)[0]));
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve);
      ws.addEventListener("error", reject);
    });

    await until("JOINED, schema, snapshot and SYNC_END", () =>
      tags.includes(0x07) && tags.includes(0x04) && tags.includes(0x01) && tags.includes(0x05)
    );
    // The schema must arrive before the first snapshot for the client to parse it.
    assert.ok(tags.indexOf(0x04) < tags.findIndex((t) => t === 0x01), "schema must precede first snapshot");
    ws.close();
  });

  test("JWT identity: sub claim becomes the hero name; expired JWT refused", async () => {
    const client = new Client(base);
    client.auth.token = signJwt({ sub: "jwt-hero", exp: Math.floor(Date.now() / 1000) + 60 });
    const room = track(await client.create("game", {}));
    await until("hero named from jwt sub", () =>
      [...room.state.entities.values()].some((e) => e.name === "jwt-hero")
    );

    const expired = new Client(base);
    expired.auth.token = signJwt({ sub: "late", exp: Math.floor(Date.now() / 1000) - 10 });
    await assert.rejects(() => expired.joinOrCreate("game", { name: "late-guy" }));
  });

  test("clock: serverTime defined and advancing, tickRate, ping round trip", async () => {
    const client = new Client(base);
    const room = track(await client.create("game", { name: "clock" }));
    await until("entity exists", () => room.state.entities.size > 0);
    assert.ok(room.tickRate > 0, `tickRate ${room.tickRate}`);

    // serverTime is undefined until the first clock answer; then it advances.
    const before = await until("serverTime defined", () => {
      const t = room.serverTime;
      return t !== undefined ? t : null;
    });
    const after = await until("serverTime advanced", () => {
      const t = room.serverTime;
      return t !== undefined && t > before ? t : null;
    }, 3000);
    assert.ok(after > before, `serverTime ${before} -> ${after}`);
    const latency = await new Promise((resolve) => room.ping(resolve));
    assert.ok(latency >= 0 && latency < 2000, `ping ${latency}ms`);
  });

  test("raw broadcast now arrives as a tagged 'broadcast' message (A1 fixed)", async () => {
    const alice = track(await new Client(base).create("game", { name: "alice" }));
    const carol = track(await new Client(base).joinById(alice.roomId, { name: "carol" }));
    await until("carol sees both heroes", () => carol.state.entities.size === 2);

    const payloads = [];
    carol.onMessage("broadcast", (payload) => payloads.push(String(payload)));
    // Raw tap: the frames the wire actually carries, scanned synchronously.
    const wire = tapFrames(carol);
    const wireHeard = [];
    const scanWire = () => {
      for (const frame of wire.splice(0)) {
        const text = new TextDecoder().decode(frame);
        if (text.includes("hello-broadcast")) wireHeard.push(frame[0]);
      }
      return wireHeard;
    };

    alice.sendInput(new TextEncoder().encode("hello-broadcast"), true);
    await until("SDK delivered the broadcast", () => {
      scanWire();
      return payloads.includes("hello-broadcast");
    }, 3000);
    scanWire();

    // FIXED: NetCtx::broadcast wraps the payload in a TAG_MESSAGE envelope
    // (`encode_message("broadcast", data)`), so the SDK routes it as a named
    // message. `broadcast_raw` remains for guests that frame manually.
    assert.ok(wireHeard.length > 0, "guest broadcast never left the server");
    assert.equal(wireHeard[0], 0x02, "broadcast frame carries a tag envelope");
    assert.ok(payloads.includes("hello-broadcast"), "SDK never delivered the broadcast payload");
  });

  test("typed input -> CygMessage event, commands, acks, unreliable diff", async () => {
    const client = new Client(base);
    const room = track(await client.create("game", { name: "typed" }));
    await until("hero", () => room.state.entities.size === 1);
    const hero = room.state.entities.get(Number(room.sessionId));

    let moved = null;
    const anyEvents = [];
    room.onEvent("Moved", (ev) => (moved = ev));
    room.onAnyEvent((ev) => anyEvents.push(ev));
    const xBefore = hero.x;
    const seq = room.sendCommand(Input.Move({ dx: 2.5, dy: 0 }));
    await until("Moved event", () => moved !== null);
    assert.equal(moved.id, Number(room.sessionId));
    assert.equal(moved.x, xBefore + 2.5);
    assert.ok(anyEvents.some((e) => e.type === "Moved"));

    const acked = [];
    room.onCommandAck((n) => acked.push(n));
    const seq2 = room.sendCommand(new TextEncoder().encode("step"));
    await until("command applied", () => hero.x === seq2);
    await until("ack seen", () => acked.includes(seq2), 3000);
    assert.ok(room.lastCommandAck?.number >= seq2, "lastCommandAck tracks acks");

    // Unreliable field diff via a named message ("move" -> x += 5).
    room.send("move");
    await until("unreliable x applied", () => hero.x === seq2 + 5);
  });

  test("consented leave: close 4000, seat freed instantly, others see removal; no server-side leave webhook", async () => {
    const stays = track(await new Client(base).create("game", { name: "stays" }));
    const leaver = track(await new Client(base).joinById(stays.roomId, { name: "leaver" }));
    await until("two heroes", () => stays.state.entities.size === 2);

    const removed = [];
    stays.state.entities.onRemove((_e, id) => removed.push(id));
    let code = null;
    leaver.onLeave((c) => (code = c));

    leaver.leave();
    await until("close event", () => code === 4000);
    await until("hero removed on peer", () => removed.includes(Number(leaver.sessionId)));

    // OBSERVED: the server itself never notifies the backend about a leave —
    // webhooks are guest-initiated only (the AS fixture asks for "left" itself).
    // Fresh joins still work, which is the guarantee the backend path cares about.
    const again = track(await new Client(base).joinById(stays.roomId, { name: "again" }));
    await until("again joined", () => again.state.entities.size === 2);
    assert.equal(again.roomId, stays.roomId);
  });

  test("drop and reconnect: held messages flush in order, state restored", async () => {
    const room = track(await new Client(base).create("game", { name: "dropper" }));
    await until("hero", () => room.state.entities.size === 1);
    room.send("hit"); // hp 90 before the loss
    await until("hp 90", () => room.state.entities.get(Number(room.sessionId))?.hp === 90);

    let dropped = false;
    let reconnected = false;
    room.onDrop(() => (dropped = true));
    room.onReconnect(() => (reconnected = true));

    const pongs = [];
    room.onMessage("pong", (t) => pongs.push(t));

    room.ws.close(); // unannounced loss; on_drop holds the seat for 15 s
    await until("drop", () => dropped);

    // Messages sent while the seat is lost are held in the core.
    room.send("ping", "one");
    room.send("ping", "two");
    room.send("ping", "three");
    await until("reconnect", () => reconnected);
    // Held frames flush after the seat is confirmed; give them a beat.
    await until("held pongs flushed", () => pongs.length === 3, 4000);
    assert.deepEqual(pongs, ["one", "two", "three"], "held messages must flush in order");
    await until("state restored", () => room.state.entities.get(Number(room.sessionId))?.hp === 90);
  });

  test("fresh Client.reconnect(token) resumes the held seat (with app-level retry)", async () => {
    const room = track(await new Client(base).create("game", { name: "handoff" }));
    await until("hero", () => room.state.entities.size === 1);
    room.send("hit");
    await until("hp 90", () => room.state.entities.get(Number(room.sessionId))?.hp === 90);
    const sessionId = room.sessionId;
    const token = room.reconnectionToken;
    room.ws.close();
    // Leave without consent: on_drop holds the seat, not frees it.
    await until("socket closed", () => room.ws.readyState > 1);

    // OBSERVED GAP: a fresh Client.reconnect makes ONE attempt; if the server
    // has not yet processed the loss (held the seat) the attempt fails with
    // 1006 and the caller must retry. Real apps retry, so we do too.
    const deadline = Date.now() + 4000;
    let resumed = null;
    while (!resumed && Date.now() < deadline) {
      try {
        resumed = track(await new Client(base).reconnect(token));
      } catch {
        await new Promise((r) => setTimeout(r, 150));
      }
    }
    assert.ok(resumed, "reconnect(token) never succeeded within 4 s");
    assert.equal(resumed.sessionId, sessionId, "same seat after resume");
    await until("state restored after fresh resume", () =>
      resumed.state.entities.get(Number(resumed.sessionId))?.hp === 90
    );
  });

  test("queue seats a group in one new room and the lobby announces it", async () => {
    const lobby = track(await new Client(base).joinOrCreate("lobby"));
    const announced = [];
    lobby.onMessage("+", (listing) => announced.push(listing.id));

    const client = new Client(base);
    const matched = [];
    for (let i = 0; i < 2; i++) {
      const queue = track(await client.joinOrCreate("queue"));
      queue.onMessage("match_ready", (seat) => matched.push({ queue, seat }));
    }
    await until("match found", () => matched.length === 2, 15000);
    assert.equal(matched[0].seat.roomId, matched[1].seat.roomId, "both members in one match room");

    const players = [];
    for (const { queue, seat } of matched) {
      assert.equal(seat.roomType, "game", "match room is the configured match_room");
      queue.leave();
      const room = track(await client.consumeSeatReservation(seat));
      players.push(room);
    }
    await until("both in the match", () => players[0].state.entities.size === 2, 10000);
    await until("lobby event", () => announced.includes(matched[0].seat.roomId), 10000);
  });

  test("empty room is reaped and disappears from matchmaking", async () => {
    const room = track(await new Client(base).create("game", { name: "short-lived" }));
    const roomId = room.roomId;
    room.leave();
    const gone = await until("room reaped", async () => {
      const list = await fetch(`${base}/matchmake/rooms`).then((r) => r.json());
      return !list.some((r) => r.id === roomId);
    }, 8000);
    assert.ok(gone);
    await assert.rejects(() => new Client(base).joinById(roomId, {}));
  });

  test("full room: joinOrCreate never crowds into it", async () => {
    const first = track(await new Client(base).create("game", { name: "f1" }));
    const clients = [new Client(base), new Client(base), new Client(base)];
    for (let i = 0; i < 3; i++) {
      track(await clients[i].joinById(first.roomId, { name: `m${i}` }));
    }
    await until("room full", () => first.state.entities.size === 4);

    // The full room must not accept anyone; joinOrCreate lands elsewhere.
    await assert.rejects(() => new Client(base).joinById(first.roomId, { name: "crowder" }));
    const fifth = track(await new Client(base).joinOrCreate("game", { name: "fifth" }));
    assert.notEqual(fifth.roomId, first.roomId, "joinOrCreate must not return the full room");
    await until("fifth is seated somewhere working", () => fifth.state.entities.size >= 1);
  });

  test("onTimedState fires with server timestamps for Rust auto-synced state", async () => {
    const room = track(await new Client(base).create("game", { name: "timed" }));
    await until("hero", () => room.state.entities.size === 1);
    const timed = [];
    room.onTimedState((serverMs, inputSeq, payload) => timed.push({ serverMs, inputSeq, payload }));
    for (let i = 0; i < 4; i++) {
      room.send("move"); // x += 5 each time
      await sleep(150);
    }
    await until("timed state", () => timed.length >= 3, 3000);
    // (serverMs, inputSeq, payload), in that order.
    for (const t of timed) {
      assert.equal(typeof t.serverMs, "number");
      assert.equal(typeof t.inputSeq, "number");
      assert.ok(t.payload instanceof Uint8Array && t.payload.length > 0, "payload is the state frame");
    }
    for (let i = 1; i < timed.length; i++) {
      assert.ok(timed[i].serverMs >= timed[i - 1].serverMs, "server time never goes backwards");
    }
    assert.ok(timed.at(-1).serverMs > timed[0].serverMs, "server time advances across ticks");
    const st = room.stateTime;
    assert.ok(st, "stateTime is stamped");
    assert.equal(st.serverTime, timed.at(-1).serverMs, "stateTime follows the newest stamp");
    assert.ok(st.tick > 0);
    await until("clock", () => room.serverTime !== undefined, 3000);
    assert.ok(
      Math.abs(room.serverTime - st.serverTime) < 3000,
      `stamps share the clock of room.serverTime (${room.serverTime} vs ${st.serverTime})`,
    );
  });

  test("interpolation follows the server's stamps, not arrival time", async () => {
    const room = track(await new Client(base).create("game", { name: "interp" }));
    await until("hero", () => room.state.entities.size === 1);
    const [id] = room.state.entities.keys();
    room.interpolate(["x"], { delay: 100, extrapolate: 0 });
    await until("render clock", () => room.renderTime !== undefined, 3000);
    const samples = [];
    const stop = Date.now() + 1500;
    let sent = 0;
    while (Date.now() < stop) {
      if (sent < 4 && Date.now() > stop - 1500 + sent * 250) {
        room.send("move");
        sent++;
      }
      const v = room.sample(id, "x");
      if (v !== undefined) samples.push(v);
      await sleep(15);
    }
    assert.ok(samples.length > 20);
    for (let i = 1; i < samples.length; i++) {
      assert.ok(
        samples[i] >= samples[i - 1] - 1e-3,
        `monotone while x only grows: ${samples.map((v) => v.toFixed(2)).join(" ")}`,
      );
    }
    assert.ok(samples.at(-1) <= 20 + 1e-3 && samples[0] >= 0);
    const between = samples.filter((v) => v > 0.01 && v < 19.99 && Math.abs(v % 5) > 0.01);
    assert.ok(between.length > 0, "values are interpolated between the 5-unit steps");
    assert.ok(room.stateTime, "interpolation ran on stamped state");
  });

  test("Vec<T> message fields round-trip through the Rust guest (cyg.js codec)", async () => {
    const codec = defineMessage([
      ["Damage", [["amount", "i32"]]],
      ["Emote", [["text", "string"]]],
      ["Ready", []],
      ["Roster", [["ids", "vec:i32"], ["names", "vec:string"]]],
    ]);
    const room = track(await new Client(base).create("game", { name: "lists" }));
    await until("hero", () => room.state.entities.size === 1);
    const got = [];
    room.onEnum(codec, (m) => got.push(m));
    room.sendEnum(codec.Roster({ ids: [10, 20, 30], names: ["x", "yé", ""] }));
    await until("reversed roster", () => got.some((m) => m.type === "Roster"));
    assert.deepEqual(got.find((m) => m.type === "Roster"), {
      type: "Roster", ids: [30, 20, 10], names: ["", "yé", "x"],
    });
    room.sendEnum(codec.Roster({ ids: [], names: [] }));
    await until("empty roster", () => got.filter((m) => m.type === "Roster").length === 2);
    // A count that lies is dropped by the server, which keeps serving.
    room.sendEnum(new Uint8Array([3, 0xff, 0xff]));
    room.sendEnum(codec.Ready());
    await until("still alive", () => got.some((m) => m.type === "Ready"));
  });

  test("reliable and unreliable frames are both stamped", async () => {
    const room = track(await new Client(base).create("game", { name: "both-kinds" })); // `hit` is reliable, `move` unreliable
    await until("hero", () => room.state.entities.size === 1);
    const stamps = [];
    room.onTimedState((ms) => stamps.push(ms));
    room.send("hit");
    room.send("move");
    await until("both stamped", () => stamps.length >= 2, 3000);
  });

  test("room.state is always defined, supports listen, and keeps Object.prototype clean", async () => {
    const room = track(await new Client(base).create("game", { name: "state-proxy" }));
    assert.ok(room.state);
    assert.equal(room.state.constructor, undefined);
    assert.equal(room.state.toString, undefined);
    assert.ok(!("toString" in room.state));
    // Early listener queued on a child path before/without root field never throws
    const earlyOff = room.state.players.onAdd(() => {});
    assert.equal(typeof earlyOff, "function");
    earlyOff();
    // Entities still sync normally and room.state.root is not exposed
    await until("hero", () => room.state.entities.size === 1);
    assert.ok(!("root" in room.state));
    assert.ok(!Object.keys(room.state).includes("root"));
  });
});

// Rate limiting needs loopback exemptions off, which would disturb every other
// flow, so it gets its own server.
// `room.predictWasm` (cyg_web pkg + the cyg-shared-engine C ABI) has no other
// coverage anywhere; this runs it against a live room.
describe("predictWasm over cyg_web (own server)", { skip: missing }, () => {
  let stack;

  before(async () => {
    if (!existsSync(guestWasm)) {
      execFileSync(
        "cargo",
        [
          "build", "--release", "--target", "wasm32-unknown-unknown",
          "--manifest-path", guestManifest, "--target-dir", guestTarget,
        ],
        { cwd: root, stdio: "inherit" }
      );
    }
    execFileSync(
      "cargo",
      [
        "build", "--release", "--target", "wasm32-unknown-unknown",
        "--manifest-path", predictManifest, "--target-dir", predictTarget,
      ],
      { cwd: root, stdio: "inherit" }
    );
    execFileSync(
      "cargo",
      [
        "build", "--release", "--target", "wasm32-unknown-unknown",
        "--manifest-path", worldManifest, "--target-dir", worldTarget,
      ],
      { cwd: root, stdio: "inherit" }
    );
    await initCygWeb(readFileSync(cygWebWasm));
    const spawned = await spawnServer("");
    stack = spawned;
  });

  test("a world-aware step agrees with the server when the world matches, and is corrected when it does not", async () => {
    const client = new WebClient(stack.base);
    const room = await client.joinOrCreate("game", JSON.stringify({ name: "worldly" }));
    const id = Number(room.sessionId);
    await until("entity", () => room.state.entity(id));
    const hero = room.state.entity(id);
    await until("room.input schema synced", () => typeof room.input?.Move === "function");
    const moveOne = room.input.Move(1.0, 0.0);
    const bytes = new Uint8Array(readFileSync(worldWasm));

    // The race has started and no car boosts: the same rule the server runs.
    const contexts = [];
    const open = await room.predictWasm(id, bytes, {
      fields: ["x"],
      world: (ctx) => (contexts.push(ctx), { server_time: 1000, go_at: 0, cars: [] }),
    });
    const seq = open.command(moveOne);
    assert.equal(contexts[0].seq, seq, "the getter is told the command's number");
    assert.equal(contexts[0].entity, id);
    assert.ok(open.view()[0] > 0.05, "the world-aware step moved the prediction at once");
    await until("server applied", () => hero.getF32("x") === seq, 4000);
    await until("agrees", () => Math.abs(open.view()[0] - seq) < 0.35, 3000);
    await until("world released after the ack", () => open.pendingWorlds === 0, 3000);

    // The world says the race has not started, so the client predicts no move; the
    // server moves anyway and its answer wins.
    const gated = await room.predictWasm(id, bytes, {
      fields: ["x"],
      world: () => ({ server_time: 0, go_at: 1e12, cars: [] }),
    });
    const before = hero.getF32("x");
    const seq2 = gated.command(moveOne);
    assert.ok(Math.abs(gated.view(0)[0] - before) < 0.05, "gated: no predicted move");
    await until("server moved", () => hero.getF32("x") === before + 1, 4000);
    await until("prediction corrected to the server", () => Math.abs(gated.view()[0] - (before + 1)) < 0.35, 3000);
    assert.ok(seq2 > seq);
    room.leave();
  });

  test("predictWasm loads a shared Rust step module and predicts ahead of the server", async () => {
    const client = new WebClient(stack.base);
    const room = await client.joinOrCreate("game", JSON.stringify({ name: "predictor" }));
    const id = Number(room.sessionId);
    await until("entity exists", () => room.state.entity(id) !== null && room.state.entity(id) !== undefined);
    const hero = room.state.entity(id);

    const wasmBytes = new Uint8Array(readFileSync(predictWasm));
    // Auto-reads cyg_fields() from the WASM module without manually passing ["x"].
    const pred = await room.predictWasm(id, wasmBytes);

    // One command (`Input::Move(1, 0)` via room.input Proxy synced on join):
    // both `rust_guest` and `predict_basic_fixture` add `dx = 1.0` to `x`.
    await until("room.input schema synced", () => typeof room.input?.Move === "function");
    const moveOne = room.input.Move(1.0, 0.0);
    const seq = pred.command(moveOne);
    assert.ok(typeof seq === "number" && seq > 0, `command returned ${seq}`);

    // Immediately after the command the predicted view must already have moved
    // off the server's old value — proof the WASM step actually ran.
    const first = pred.view()[0];
    assert.ok(first > 0.05, `view did not move after command (${first}); WASM step never ran`);

    // Then it converges to the authoritative value.
    await until("view converges to server x", () => {
      const v = pred.view()[0];
      return Number.isFinite(v) && Math.abs(v - seq) < 0.35;
    }, 3000);

    // The second command keeps the loop working.
    const seq2 = pred.command(moveOne);
    await until("server applied the second command", () => hero.getF32("x") === seq2, 4000);
    await until("second view converges", () => {
      const v = pred.view()[0];
      return Number.isFinite(v) && Math.abs(v - seq2) < 0.5;
    }, 3000);
    // The prediction intentionally sits one step ahead; within tolerance it must
    // not be diverging.
    assert.notEqual(room.driftStatus(2.0), "diverging", "prediction must not diverge from the server");
    room.leave();
  });

  after(async () => {
    if (stack) await stopServer(stack.server, stack.scratch);
  });
});

describe("429 rate limiting (own server)", { skip: missing }, () => {
  let stack;
  let hooks;

  before(async () => {
    if (!existsSync(guestWasm)) {
      execFileSync(
        "cargo",
        [
          "build", "--release", "--target", "wasm32-unknown-unknown",
          "--manifest-path", guestManifest, "--target-dir", guestTarget,
        ],
        { cwd: root, stdio: "inherit" }
      );
    }
    hooks = [];
    const backend = createHttpServer((req, res) => {
      let body = "";
      req.on("data", (chunk) => (body += chunk));
      req.on("end", () => {
        hooks.push(body);
        res.end("stored");
      });
    });
    await new Promise((r) => backend.listen(0, "127.0.0.1", r));
    const spawned = await spawnServer(`
[limits]
exempt_loopback = false
matchmake_per_ip_per_second = 2
matchmake_burst_per_ip = 3
`);
    stack = { ...spawned, backend };
  });

  test("burst beyond matchmake_burst_per_ip gets 429", async () => {
    const statuses = [];
    for (let i = 0; i < 6; i++) {
      const r = await fetch(`${stack.base}/matchmake/joinOrCreate/game`, { method: "POST", body: "{}" });
      statuses.push(r.status);
      if (r.ok) await r.json().catch(() => {});
    }
    assert.ok(statuses.includes(429), `expected a 429 among ${statuses.join(",")}`);
    assert.ok(statuses.filter((s) => s === 200).length >= 3, "first burst-sized requests pass");
  });

  after(async () => {
    if (stack) {
      stack.backend.close();
      await stopServer(stack.server, stack.scratch);
    }
  });
});

describe("5A-5D E2E: broadcast_except, typed join options rejection, and RoomClock on_timer", () => {
  let stack;

  before(async () => {
    stack = await spawnServer();
  });

  test("bad join options type is rejected by on_auth", async () => {
    const client = new Client(stack.base);
    await assert.rejects(() => client.joinOrCreate("game", { name: 12345 }));
  });

  test("broadcast_except skips sender and RoomClock on_timer fires Paused", async () => {
    const c1 = new Client(stack.base);
    const c2 = new Client(stack.base);
    const r1 = await c1.joinOrCreate("game", { name: "alice" });
    const r2 = await c2.joinById(r1.roomId, { name: "bob" });

    const r1Events = [];
    const r2Events = [];
    r1.onMessage("Moved", (d) => r1Events.push(d));
    r2.onMessage("Moved", (d) => r2Events.push(d));

    const r1Paused = new Promise((resolve) => r1.onMessage("Paused", resolve));
    const r2Paused = new Promise((resolve) => r2.onMessage("Paused", resolve));

    r1.send("bcast_except");
    await new Promise((r) => setTimeout(r, 120));
    assert.equal(r1Events.length, 0, "sender must not receive broadcast_except");
    assert.equal(r2Events.length, 1, "other client must receive broadcast_except");
    assert.equal(r2Events[0].x, 999);

    r1.send("start_timer");
    await Promise.all([r1Paused, r2Paused]);

    r1.leave(true);
    r2.leave(true);
  });

  after(async () => {
    if (stack) {
      await stopServer(stack.server, stack.scratch);
    }
  });
});
