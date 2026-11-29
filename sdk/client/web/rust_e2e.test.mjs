// Phase 0 full-stack E2E: Rust guest (.wasm) -> engine-wasm -> engine-server -> WebSocket -> cyg.js
//
//   cargo build -p cyg-server
//   node --test sdk/client/web/rust_e2e.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Client, defineInput } from "./cyg.js";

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

const missing = !existsSync(binary) ? "build the server first: cargo build -p cyg-server" : false;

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

describe("Phase 0: rust_guest + engine-server + cyg.js full-stack E2E", { skip: missing }, () => {
  let server;
  let scratch;
  let base;
  const openRooms = [];

  before(async () => {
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

    scratch = mkdtempSync(join(tmpdir(), "cyg-rust-e2e-"));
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
    for (const r of openRooms) r.leave();
    if (server && server.exitCode === null) {
      const exited = new Promise((r) => server.once("exit", r));
      server.kill("SIGTERM");
      await exited;
    }
    if (scratch) rmSync(scratch, { recursive: true, force: true });
  });

  test("state sync (onAdd/onRemove/listen), messages, commands, auth, and reconnect", async () => {
    const client = new Client(base, undefined, { reconnection: { minDelayMs: 300 } });

    // 1. on_auth rejects "forbidden"
    await assert.rejects(() => client.joinOrCreate("game", { name: "forbidden" }));

    // 2. Alice joins -> SchemaReady + entity onAdd (hp === 100)
    const alice = await client.joinOrCreate("game", { name: "alice" });
    openRooms.push(alice);

    const added = [];
    const removed = [];
    alice.state.entities.onAdd((e, id) => added.push({ id, name: e.name, hp: e.hp }));
    alice.state.entities.onRemove((_e, id) => removed.push(id));

    await until("alice entity", () => alice.state.entities.get(Number(alice.sessionId))?.hp === 100);
    const aliceHero = alice.state.entities.get(Number(alice.sessionId));
    assert.equal(aliceHero.name, "alice");
    assert.equal(aliceHero.hp, 100);
    assert.ok(added.some((e) => e.id === Number(alice.sessionId) && e.hp === 100));

    // 3. Bob joins & leaves -> onAdd + onRemove
    const bobClient = new Client(base);
    const bob = await bobClient.joinById(alice.roomId, { name: "bob" });
    openRooms.push(bob);
    await until("bob entity on alice", () => alice.state.entities.get(Number(bob.sessionId))?.name === "bob");

    bob.leave();
    await until("bob removed on alice", () => removed.includes(Number(bob.sessionId)));

    // 4. Reliable state diff: hit -> hp === 90 + listen("hp")
    const hpEvents = [];
    aliceHero.listen("hp", (v) => hpEvents.push(v), false);
    alice.send("hit");
    await until("hero.hp === 90", () => aliceHero.hp === 90);
    assert.ok(hpEvents.includes(90));

    // 5. Unreliable field diff: move -> x === 5
    alice.send("move");
    await until("hero.x === 5", () => aliceHero.x === 5);

    // 6. Message roundtrip: ping -> pong
    let pong = null;
    alice.onMessage("pong", (text) => {
      pong = text;
    });
    alice.send("ping", "hello-rust");
    await until("pong reply", () => pong === "hello-rust");

    // 7. Numbered command -> on_command + COMMAND_ACK
    const acked = [];
    alice.onCommandAck?.((n) => acked.push(n));
    const seq = alice.sendCommand(new TextEncoder().encode("step"));
    await until("command applied", () => aliceHero.x === seq);
    if (acked.length > 0) assert.ok(acked.includes(seq));

    // 7b. Phase 1: Typed CygInput (JS -> Rust) + CygMessage (Rust -> JS onEvent & onAnyEvent)
    let movedEv = null;
    const anyEvents = [];
    alice.onEvent("Moved", (ev) => {
      movedEv = ev;
    });
    alice.onAnyEvent((ev) => anyEvents.push(ev));
    alice.sendCommand(Input.Move({ dx: 3, dy: 0 }));
    await until("Moved event received", () => movedEv !== null);
    assert.equal(movedEv.id, Number(alice.sessionId));
    assert.equal(movedEv.x, seq + 3);
    assert.ok(anyEvents.some((e) => e.type === "Moved" && e.id === Number(alice.sessionId) && e.x === seq + 3));

    // 8. Drop + reconnect retains state (hero.hp === 90)
    let dropped = false;
    let reconnected = false;
    alice.onDrop(() => {
      dropped = true;
    });
    alice.onReconnect(() => {
      reconnected = true;
    });
    alice.ws.close();
    await until("onDrop and onReconnect", () => dropped && reconnected);
    await until("reconnected state", () => alice.state.entities.get(Number(alice.sessionId))?.hp === 90);
  });

  test("cyg.js propagates AuthError code and message from on_auth and invalid JoinOptions", async () => {
    const client = new Client(base);

    await assert.rejects(
      client.joinOrCreate("game", { name: "forbidden" }),
      (err) => err?.code === 403 && err?.message === "forbidden name"
    );

    await assert.rejects(
      client.joinOrCreate("game", { name: "banned" }),
      (err) => err?.code === 4003 && err?.message === "level too low"
    );

    await assert.rejects(
      client.joinOrCreate("game", { name: 123 }),
      (err) => err?.code === 400 && String(err?.message).includes("invalid join options")
    );
  });
});
