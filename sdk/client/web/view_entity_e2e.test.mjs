// E2E secrecy & leak-scan test for #[sync(view_entity)] + StateView::show/hide.
//
//   node --test sdk/client/web/view_entity_e2e.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import { Client } from "./cyg.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const binary = join(root, "target/debug/cyg-server");
const guestManifest = join(root, "crates/engine-wasm/tests/fixtures/rust_guest/Cargo.toml");
const guestTarget = join(tmpdir(), "cyg_rust_guest_target");
const guestWasm = join(guestTarget, "wasm32-unknown-unknown/release/rust_guest.wasm");

// `secrets` is the guest's second `#[sync]` map, so its key 9001 is wire id 1 * ENTITY_SPAN + 9001.
const ENTITY_SPAN = 0x1_0000;
const SECRET = ENTITY_SPAN + 9001;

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

function bytesContain(haystack, needle) {
  for (let i = 0; i <= haystack.length - needle.length; i++) {
    let ok = true;
    for (let j = 0; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) {
        ok = false;
        break;
      }
    }
    if (ok) return true;
  }
  return false;
}

describe("view_entity whole-entity secrecy E2E", { skip: missing }, () => {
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

    scratch = mkdtempSync(join(tmpdir(), "cyg-view-entity-e2e-"));
    const [port, webPort] = await freePorts();
    const config = join(scratch, "config.toml");
    writeFileSync(
      config,
      `
[auth]
jwt_secret = "view-entity-e2e-jwt-secret-01234"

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

  test("hidden entity never leaks to unauthorized peer, hide fires onRemove once, re-show fires onAdd with current state", async () => {
    const clientA = new Client(base);
    const clientB = new Client(base);

    const roomA = await clientA.create("game", { name: "alpha" });
    openRooms.push(roomA);
    const roomB = await clientB.joinById(roomA.roomId, { name: "beta" });
    openRooms.push(roomB);

    const bFrames = [];
    const origWsB = roomB.ws;
    if (origWsB && typeof origWsB.addEventListener === "function") {
      origWsB.addEventListener("message", (ev) => {
        if (ev.data instanceof ArrayBuffer) {
          bFrames.push(new Uint8Array(ev.data));
        }
      });
    }

    const aAdds = [];
    const aRemoves = [];
    const bAdds = [];
    roomA.state.entities.onAdd((_e, id) => {
      if (id === SECRET) aAdds.push(id);
    });
    roomA.state.entities.onRemove((_e, id) => {
      if (id === SECRET) aRemoves.push(id);
    });
    roomB.state.entities.onAdd((_e, id) => {
      if (id === SECRET) bAdds.push(id);
    });

    // A spawns secret entity SECRET (visible to A only)
    roomA.send("secret_spawn", "");
    await until("entity SECRET visible on A", () => roomA.state.entities.get(SECRET)?.card_val === 777);
    assert.equal(roomA.state.entities.get(SECRET)?.card_x, 123.5);
    assert.equal(roomA.state.entities.get(SECRET)?.card_hand, 99);
    assert.deepEqual(aAdds, [SECRET]);

    // Give B a couple of ticks to ensure nothing leaked
    await new Promise((r) => setTimeout(r, 120));
    assert.ok(bFrames.length > 0, "frame capture on B must be live, else the leak scan is vacuous");
    assert.equal(roomB.state.entities.get(SECRET), undefined);
    assert.deepEqual(bAdds, []);

    const idBytes = new Uint8Array(new Int32Array([SECRET]).buffer);
    const xBytes = new Uint8Array(new Float32Array([123.5]).buffer);
    for (const frame of bFrames) {
      assert.equal(bytesContain(frame, idBytes), false, "secret entity id leaked to unauthorized client B");
      assert.equal(bytesContain(frame, xBytes), false, "secret entity coord leaked to unauthorized client B");
    }

    // Hide SECRET from A -> onRemove fires once, entities.get(SECRET) undefined
    roomA.send("secret_hide", "");
    await until("entity SECRET removed on A", () => roomA.state.entities.get(SECRET) === undefined);
    assert.deepEqual(aRemoves, [SECRET]);

    // Mutate while hidden from both A and B
    roomA.send("secret_move", "");
    await new Promise((r) => setTimeout(r, 120));
    assert.equal(roomA.state.entities.get(SECRET), undefined);
    assert.equal(roomB.state.entities.get(SECRET), undefined);

    // Re-show to A -> onAdd fires again with current mutated values (888, 456.25)
    roomA.send("secret_show", "");
    await until("entity SECRET re-added on A", () => roomA.state.entities.get(SECRET)?.card_val === 888);
    assert.equal(roomA.state.entities.get(SECRET)?.card_x, 456.25);
    assert.deepEqual(aAdds, [SECRET, SECRET]);
  });
});
