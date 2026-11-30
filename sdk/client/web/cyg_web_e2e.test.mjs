// Phase 3 Parity E2E: rust_guest (.wasm) -> engine-wasm -> engine-server -> WebSocket -> generated cyg_web.js
//
//   node --test sdk/client/web/cyg_web_e2e.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { defineInput, defineMessage } from "./cyg.js";
import init, { Client } from "./pkg/cyg_web.js";

const RoomMsg = defineMessage([
  ["Damage", [["amount", "i32"]]],
  ["Emote", [["text", "string"]]],
  ["Ready", []],
  ["Roster", [["ids", "vec:i32"], ["names", "vec:string"]]],
]);

const Input = defineInput({
  Move: [["dx", "f32"], ["dy", "f32"]],
  Jump: [],
  Shoot: [["target", "i32"]],
});

const root = fileURLToPath(new URL("../../../", import.meta.url));
const binary = join(root, "target/debug/cyg-server");
const cygWebWasm = join(root, "sdk/client/web/pkg/cyg_web_bg.wasm");
const guestManifest = join(root, "crates/engine-wasm/tests/fixtures/rust_guest/Cargo.toml");
const guestTarget = join(tmpdir(), "cyg_rust_guest_target");
const guestWasm = join(guestTarget, "wasm32-unknown-unknown/release/rust_guest.wasm");

const missing = !existsSync(binary) ? "build the server first: cargo build --bin cyg-server" : false;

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

describe("Phase 3: generated cyg_web.js + engine-server + rust_guest E2E", { skip: missing }, () => {
  let server;
  let scratch;
  let base;
  const openRooms = [];

  before(async () => {
    await init(readFileSync(cygWebWasm));

    execFileSync(
      "cargo",
      [
        "build",
        "--release",
        "--target",
        "wasm32-unknown-unknown",
        "--manifest-path",
        guestManifest,
        "--target-dir",
        guestTarget,
      ],
      { cwd: root, stdio: "inherit" }
    );

    scratch = mkdtempSync(join(tmpdir(), "cyg-web-e2e-"));
    const [port, webPort] = await freePorts();
    const config = join(scratch, "config.toml");
    writeFileSync(
      config,
      `
[auth]
jwt_secret = "rust-e2e-jwt-secret-0123456789ab"

[rooms.game]
max_clients = 4
`
    );

    server = spawn(
      binary,
      ["--config", config, "--port", String(port), "--web-port", String(webPort), "--wasm", guestWasm, "--log-level", "warn"],
      { stdio: ["ignore", "inherit", "inherit"] }
    );

    base = `http://127.0.0.1:${webPort}`;
    const deadline = Date.now() + 10_000;
    while (!(await fetch(`${base}/readyz`).then((r) => r.ok, () => false))) {
      if (Date.now() > deadline || server.exitCode !== null) {
        throw new Error("cyg-server did not start");
      }
      await new Promise((r) => setTimeout(r, 50));
    }
  });

  after(async () => {
    for (const r of openRooms) r.leave(true);
    if (server && server.exitCode === null) {
      const exited = new Promise((r) => server.once("exit", r));
      server.kill("SIGTERM");
      await exited;
    }
    if (scratch) rmSync(scratch, { recursive: true, force: true });
  });

  test("RoomState, EntityView, listen, CygMessage events, CygInput, and interpolation via cyg_web.js", async () => {
    const client = new Client(base);

    // 1. on_auth rejects "forbidden"
    await assert.rejects(() => client.joinOrCreate("game", JSON.stringify({ name: "forbidden" })));

    // 2. Alice joins -> RoomState.onAdd + EntityView
    const alice = await client.joinOrCreate("game", JSON.stringify({ name: "alice" }));
    openRooms.push(alice);
    const aliceId = Number(alice.sessionId);

    const added = [];
    const removed = [];
    alice.state.onAdd((view, id) => added.push({ id, hp: view.getI32("hp"), name: view.getStr("name") }), true);
    alice.state.onRemove((_v, id) => removed.push(id));

    await until("alice entity in cyg_web", () => alice.state.entity(aliceId)?.getI32("hp") === 100);
    const heroView = alice.state.entity(aliceId);
    assert.equal(heroView.getStr("name"), "alice");
    assert.ok(added.some((e) => e.id === aliceId && e.hp === 100));

    // 3. Bob joins & leaves -> onAdd + onRemove
    const bob = await new Client(base).joinById(alice.roomId, JSON.stringify({ name: "bob" }));
    openRooms.push(bob);
    const bobId = Number(bob.sessionId);
    await until("bob in alice.state", () => alice.state.entity(bobId)?.getStr("name") === "bob");

    bob.leave(true);
    await until("bob removed in alice.state", () => removed.includes(bobId));

    // 4. listen("hp") only fires when hp changes
    const hpUpdates = [];
    heroView.listen("hp", (v) => hpUpdates.push(v));
    alice.send("hit", "{}");
    await until("hero hp === 90", () => heroView.getI32("hp") === 90);
    assert.deepEqual(hpUpdates, [90]);

    // 5. Typed CygInput -> Rust -> CygMessage (onEvent & onAnyEvent)
    let moved = null;
    const anyEvents = [];
    alice.onEvent("Moved", (ev) => {
      moved = ev;
    });
    alice.onAnyEvent((ev) => anyEvents.push(ev));
    const seq = alice.sendCommand(Input.Move({ dx: 4, dy: 0 }));
    assert.ok(typeof seq === "number");
    await until("Moved event in cyg_web", () => moved !== null);
    assert.equal(moved.id, aliceId);
    assert.equal(moved.x, 4);
    assert.ok(anyEvents.some((e) => e.type === "Moved" && e.id === aliceId && e.x === 4));

    // 6. Message roundtrip: ping -> pong
    let pong = null;
    alice.onMessage("pong", (text) => {
      pong = text;
    });
    alice.send("ping", "hello-cyg-web");
    await until("pong in cyg_web", () => pong === "hello-cyg-web");

    // 7. Drift status check
    assert.equal(alice.driftStatus(), "matched");

    // 8. getAvailableRooms, join, and consumeSeatReservation
    const rooms = await client.getAvailableRooms("game");
    assert.ok(Array.isArray(rooms) && rooms.some((r) => r.id === alice.roomId && r.variant === "game"));

    const carol = await client.join("game", JSON.stringify({ name: "carol" }));
    openRooms.push(carol);
    assert.equal(carol.roomId, alice.roomId);
    carol.leave(true);

    const seatResp = await fetch(`${base}/matchmake/joinById/${alice.roomId}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ name: "dave" }),
    });
    assert.equal(seatResp.status, 200);
    const dave = await client.consumeSeatReservation(await seatResp.json());
    openRooms.push(dave);
    assert.equal(dave.roomId, alice.roomId);
    dave.leave(true);

    // 9. Lobby helper: joinLobby tracks initial rooms + live "+" updates
    const lobby = await client.joinLobby();
    openRooms.push(lobby);
    await until("lobby has game room", () => lobby.rooms.some((r) => r.id === alice.roomId));
    const lobbyAdded = [];
    lobby.onAdd((id, listing) => lobbyAdded.push({ id, variant: listing.variant }));
    const extra = await client.create("game", JSON.stringify({ name: "eve" }));
    openRooms.push(extra);
    await until("lobby.onAdd saw extra room", () => lobbyAdded.some((e) => e.id === extra.roomId));
    extra.leave(true);
    lobby.leave(true);

    // 10. Byte-by-byte enum messaging (`room.msg.<Variant>(...)` + `room.onEnum` via `__bin_schema`)
    await until("room.msg schema synced on join", () => typeof alice.msg?.Damage === "function");
    const binReceived = [];
    alice.onEnum((msg) => binReceived.push(msg));
    alice.msg.Damage({ amount: 15 });
    await until("hero hp === 75 after room.msg.Damage", () => heroView.getI32("hp") === 75);
    await until("binary Damage echoed back", () =>
      binReceived.some((m) => m.type === "Damage" && m.amount === 15)
    );
    alice.msg.Emote({ text: "gg" });
    await until("binary Emote broadcast decoded", () =>
      binReceived.some((m) => m.type === "Emote" && m.text === "gg")
    );
    // Explicit defineMessage + sendEnum also stays compatible
    alice.sendEnum(RoomMsg.Ready());
    await until("binary Ready echoed back", () =>
      binReceived.some((m) => m.type === "Ready")
    );

    // Vec<T> fields: a list goes out as `u16 count + elements`, the server answers reversed.
    alice.msg.Roster({ ids: [1, -2, 3], names: ["ann", "bé"] });
    await until("Roster answered reversed", () =>
      binReceived.some(
        (m) =>
          m.type === "Roster" &&
          JSON.stringify(m.ids) === "[3,-2,1]" &&
          JSON.stringify(m.names) === '["bé","ann"]'
      )
    );
    alice.sendEnum(RoomMsg.Roster({ ids: [], names: [] }));
    await until("empty Roster answered", () =>
      binReceived.some((m) => m.type === "Roster" && m.ids.length === 0 && m.names.length === 0)
    );

    // 11. Zero-codegen room.input Proxy synced via `__input_schema` on join
    await until("room.input schema synced on join", () => typeof alice.input?.Move === "function");
    moved = null;
    const seq2 = alice.sendCommand(alice.input.Move(2, 0));
    assert.ok(typeof seq2 === "number");
    await until("Moved event after room.input.Move(2, 0)", () => moved !== null);
    assert.equal(moved.id, aliceId);
    assert.equal(moved.x, 6);
  });

  test("cyg_web onLeave/onDrop/onReconnect return working Unsubscribe functions", async () => {
    const room = await new Client(base).joinOrCreate("game", JSON.stringify({ name: "frank" }));
    openRooms.push(room);

    for (const name of ["onLeave", "onDrop", "onReconnect"]) {
      const off = room[name](() => {});
      assert.equal(typeof off, "function", `${name} must return an unsubscribe function`);
      off();
      off(); // idempotent
    }

    const kept = [];
    const removed = [];
    room.onLeave((code) => kept.push(code));
    const off = room.onLeave((code) => removed.push(code));
    off();
    room.leave(true);
    await until("kept onLeave listener fired", () => kept.length > 0);
    assert.equal(removed.length, 0, "unsubscribed onLeave listener must not fire");
  });

  test("cyg_web propagates AuthError code and message from on_auth and invalid JoinOptions", async () => {
    const client = new Client(base);

    await assert.rejects(
      client.joinOrCreate("game", JSON.stringify({ name: "forbidden" })),
      (err) => err?.code === 403 && err?.message === "forbidden name"
    );

    await assert.rejects(
      client.joinOrCreate("game", JSON.stringify({ name: "banned" })),
      (err) => err?.code === 4003 && err?.message === "level too low"
    );

    await assert.rejects(
      client.joinOrCreate("game", JSON.stringify({ name: 123 })),
      (err) => err?.code === 400 && String(err?.message).includes("invalid join options")
    );
  });
});
