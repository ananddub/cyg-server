// Starts a REAL cyg-server (target/debug/cyg-server) with the trash-panda room and connects cyg-web
// clients through the client's own `NetRoom` adapter. Node >= 22 runs the TypeScript net modules as is.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join as pjoin } from "node:path";
import { fileURLToPath } from "node:url";

import { initCygWeb, NetRoom } from "../src/net/CygNet.ts";

const here = dirname(fileURLToPath(import.meta.url));
export const root = pjoin(here, "../../../..");
export const exampleDir = pjoin(root, "examples/trash-panda");
export const server_bin = process.env.CYG_SERVER_BIN || pjoin(root, "target/debug/cyg-server");
// `cyg build` of the single crate: one game.wasm (the room) and game.predict.wasm (its sliced prediction half)
export const outDir = pjoin(tmpdir(), "trash_panda_cyg_build");
export const prodWasm = pjoin(outDir, "game.wasm");
export const predictWasmPath = pjoin(outDir, "game.predict.wasm");
export const cygBin = process.env.CYG_BIN || pjoin(root, "target/debug/cyg");
export const cygWebWasm = pjoin(root, "sdk/client/web/pkg/cyg_web_bg.wasm");

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export async function until(what, check, timeout = 6000, every = 15) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const v = await check();
    if (v) return v;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
    await sleep(every);
  }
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

/** A game port whose successor (the websocket port) is free too, and an HTTP port. */
async function freePorts() {
  for (;;) {
    const port = await tryListen(0);
    const web = await tryListen(0);
    if (port && port < 65535 && web !== port && web !== port + 1 && (await tryListen(port + 1))) return [port, web];
  }
}

/** Build what the test needs (cargo is incremental: a no-op when current). */
export function build({ dev = false } = {}) {
  const env = { ...process.env };
  delete env.RUSTFLAGS;
  delete env.CARGO_ENCODED_RUSTFLAGS;
  if (!existsSync(server_bin)) execFileSync("cargo", ["build", "-p", "cyg-server"], { cwd: root, stdio: "inherit", env });
  execFileSync("cargo", ["build", "-p", "cyg"], { cwd: root, stdio: "inherit", env });
  execFileSync(cygBin, ["build", "--dir", exampleDir, "--no-client", "--out", outDir], { cwd: root, stdio: "inherit", env });
  if (!dev) return { wasm: prodWasm };
  // the `dev` feature adds the dbg_* messages (teleport, force a round phase, drop into a sewer)
  const target = pjoin(tmpdir(), "trash_panda_e2e_dev");
  execFileSync(
    "cargo",
    ["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path", pjoin(exampleDir, "Cargo.toml"), "--features", "dev", "--target-dir", target],
    { cwd: root, stdio: "inherit", env },
  );
  return { wasm: pjoin(target, "wasm32-unknown-unknown/release/trash_panda.wasm") };
}

/**
 * Start cyg-server with `examples/trash-panda/cyg.toml` as shipped and the room module given with
 * `--wasm` (the binary only loads a room from the flag; the config's `wasm_module` is not read).
 */
export async function startServer({ wasm = prodWasm } = {}) {
  await initCygWeb(readFileSync(cygWebWasm));
  const [port, webPort] = await freePorts();
  const args = ["--config", "cyg.toml", "--port", String(port), "--web-port", String(webPort), "--wasm", wasm, "--log-level", "warn"];
  const child = spawn(server_bin, args, { cwd: exampleDir, stdio: ["ignore", "pipe", "pipe"] });
  // keep the server's output (warn level) so a test can assert there was no panic / trap
  const log = [];
  for (const [s, out] of [[child.stdout, process.stdout], [child.stderr, process.stderr]]) {
    s.on("data", (b) => { log.push(b.toString()); out.write(b); });
  }
  const base = `http://127.0.0.1:${webPort}`;
  const deadline = Date.now() + 15_000;
  while (!(await fetch(`${base}/readyz`).then((r) => r.ok, () => false))) {
    if (Date.now() > deadline || child.exitCode !== null) throw new Error("cyg-server did not start");
    await sleep(50);
  }
  return {
    base,
    log: () => log.join(""),
    async stop() {
      if (child.exitCode === null) {
        const exited = new Promise((r) => child.once("exit", r));
        child.kill("SIGTERM");
        await exited;
      }
    },
  };
}

// Remember every websocket cyg-web opens, so a test can cut one (an unannounced connection loss).
const sockets = [];
const NativeWebSocket = globalThis.WebSocket;
globalThis.WebSocket = class extends NativeWebSocket {
  constructor(...a) {
    super(...a);
    sockets.push(this);
  }
};
/** The newest websocket still open. */
export const lastSocket = () => [...sockets].reverse().find((s) => s.readyState <= 1);

/** Join the `town` room as `name` through the client's adapter. */
export async function join(base, name, look = 0, opts = {}) {
  return NetRoom.connect(base, { name, look, ...opts });
}

export const city = JSON.parse(readFileSync(pjoin(exampleDir, "src/sim/data/city.json"), "utf8"));
export const golden = JSON.parse(readFileSync(pjoin(exampleDir, "src/sim/data/golden-world.json"), "utf8"));
/** `game.predict.wasm`: the Rust step the browser predicts with (built by `build()`). */
export const predictWasm = () => new Uint8Array(readFileSync(predictWasmPath));
export const Mode = { Foot: 0, Driving: 1, Roof: 2, Train: 3, Knocked: 4, Dead: 5, Hidden: 6, Wall: 7, Sewer: 8, Gull: 9 };
export const Phase = { Warmup: 0, Countdown: 1, Live: 2, Victory: 3 };
