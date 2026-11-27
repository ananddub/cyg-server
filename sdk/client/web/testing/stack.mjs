// Node only: start the server under test with the end-to-end room and a webhook
// backend. Needs `cargo build -p cyg-server` and `npm install` in the AS SDK.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createTcpServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
const binary = join(root, "target/debug/cyg-server");
const sdk = join(root, "sdk/server/assemblyscript");
const asc = join(sdk, "node_modules/.bin/asc");

/** Why the stack cannot start, or `false`. */
export const missing = !existsSync(binary)
  ? "build the server first: cargo build -p cyg-server"
  : !existsSync(asc)
  ? "run npm install in sdk/server/assemblyscript"
  : false;

export const JWT_SECRET = "e2e-jwt-secret-0123456789abcdef";
export const HOOK_SECRET = "e2e-hook-secret-0123456789abcdef";

const tryListen = (port) =>
  new Promise((resolve) => {
    const probe = createTcpServer();
    probe.once("error", () => resolve(null));
    probe.listen(port, "127.0.0.1", () => {
      const bound = probe.address().port;
      probe.close(() => resolve(bound));
    });
  });

/** A game port (whose successor, the WebSocket port, is free) and an HTTP port. */
async function freePorts() {
  for (;;) {
    const port = await tryListen(0);
    const webPort = await tryListen(0);
    if (port < 65535 && webPort !== port && webPort !== port + 1 && (await tryListen(port + 1))) {
      return [port, webPort];
    }
  }
}

/** Returns `{ base, hooks, stop }`. */
export async function startStack() {
  if (missing) throw new Error(missing);
  const hooks = [];
  const scratch = mkdtempSync(join(tmpdir(), "cyg-e2e-"));
  const wasm = join(scratch, "game_room.wasm");
  execFileSync(
    asc,
    ["test/game_room.ts", "--outFile", wasm, "--runtime", "incremental", "--optimize",
      "--transform", "./transform.mjs"],
    { cwd: sdk }
  );

  const backend = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => {
      hooks.push({ headers: req.headers, body });
      res.end("stored");
    });
  });
  await new Promise((r) => backend.listen(0, "127.0.0.1", r));

  // The WebSocket listener uses `port + 1`.
  const [port, webPort] = await freePorts();
  const config = join(scratch, "config.toml");
  writeFileSync(
    config,
    `
[auth]
jwt_secret = "${JWT_SECRET}"

[features]
rewind = true

[webhook]
url = "http://127.0.0.1:${backend.address().port}/hook"
secret = "${HOOK_SECRET}"

[rooms.game]
max_clients = 3
filter_by = ["mode"]

[rooms.queue]
max_clients = 2

[rooms.queue.options]
match_room = "game"
`
  );
  const server = spawn(
    binary,
    ["--config", config, "--port", String(port), "--web-port", String(webPort),
      "--wasm", wasm, "--log-level", "warn"],
    { stdio: ["ignore", "inherit", "inherit"] }
  );

  async function stop() {
    if (server.exitCode === null) {
      const exited = new Promise((r) => server.once("exit", r));
      server.kill("SIGTERM");
      await exited;
    }
    backend.close();
    rmSync(scratch, { recursive: true, force: true });
  }

  const base = `http://127.0.0.1:${webPort}`;
  const deadline = Date.now() + 10_000;
  while (!(await fetch(`${base}/readyz`).then((r) => r.ok, () => false))) {
    if (Date.now() > deadline || server.exitCode !== null) {
      await stop();
      throw new Error("server did not start");
    }
    await new Promise((r) => setTimeout(r, 50));
  }
  return { base, hooks, stop };
}
