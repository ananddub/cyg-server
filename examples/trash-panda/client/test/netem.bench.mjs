// Prediction under a bad link: how often does the server's answer move our own raccoon?
//
// Runs INSIDE a network namespace whose loopback has `tc netem` on it (see scripts/netem-bench.sh):
// a real cyg-server, then (1) headless Chrome over WebRTC data channels through the game's own
// `Predict.reconciler`, and (2) the native `cyg-client` over raw UDP (`--example udp_netem`).
// Each walks straight for BENCH_SECS and reports the corrections (a state patch / ack that moved the
// prediction) and how many were a one-step snap (0.1–0.4 m: one command's worth at 30 Hz).
//
//   BENCH_PKG=<dir with cyg_web.js + cyg_web_bg.wasm>   serve that cyg-web build (default: sdk/client/web/pkg)
//   BENCH_UDP_BIN=<udp_netem binary>                     the native probe (default: target/debug/examples/udp_netem)
//   BENCH_ONLY=webrtc|udp
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createServer } from "vite";

import { root, sleep, startServer, until, build } from "./harness.mjs";

const chrome = process.env.CHROME_BIN || ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"].find(existsSync);
const secs = Number(process.env.BENCH_SECS ?? 8);
const only = process.env.BENCH_ONLY;
const udpBin = process.env.BENCH_UDP_BIN || join(root, "target/debug/examples/udp_netem");
if (process.env.BENCH_SKIP_BUILD !== "1") build();

async function webrtc() {
  const server = await startServer();
  const alias = process.env.BENCH_PKG
    ? [{ find: /^.*\/sdk\/client\/web\/pkg\/cyg_web\.js$/, replacement: join(process.env.BENCH_PKG, "cyg_web.js") }]
    : [];
  const vite = await createServer({
    root: new URL("..", import.meta.url).pathname,
    resolve: { alias },
    server: { port: 0, host: "127.0.0.1", fs: { strict: false } },
    logLevel: "error",
  });
  await vite.listen();
  const vitePort = vite.httpServer.address().port;
  const debugPort = 9300 + Math.floor(Math.random() * 500);
  const browser = spawn(chrome, [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows", `--remote-debugging-port=${debugPort}`,
    `--user-data-dir=${mkdtempSync(join(tmpdir(), "tp-chrome-"))}`,
    "--disable-features=WebRtcHideLocalIpsWithMdns", "--allow-loopback-in-peer-connection",
    `http://127.0.0.1:${vitePort}/`,
  ], { stdio: "ignore" });
  let cdp, nextId = 0;
  const pending = new Map();
  const call = (method, params = {}) => new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    cdp.send(JSON.stringify({ id, method, params }));
  });
  try {
    const target = await until("chrome", async () => {
      const list = await fetch(`http://127.0.0.1:${debugPort}/json`).then((r) => r.json(), () => []);
      return list.find((t) => t.type === "page");
    }, 20_000, 100);
    cdp = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((r) => (cdp.onopen = r));
    cdp.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      const p = pending.get(m.id);
      if (p) { pending.delete(m.id); m.error ? p.reject(new Error(m.error.message)) : p.resolve(m.result); }
    };
    await call("Runtime.enable");
    await call("Page.enable");
    await call("Page.bringToFront");
    await call("Emulation.setFocusEmulationEnabled", { enabled: true });
    await sleep(500);
    const r = await call("Runtime.evaluate", {
      awaitPromise: true, returnByValue: true,
      expression: `(async () => {
        const { NetRoom, EID } = await import("/src/net/CygNet.ts");
        const { Predict } = await import("/src/net/Predict.ts");
        const W = await import("/src/net/PredictWasm.ts");
        const net = await NetRoom.connect(${JSON.stringify(server.base)}, { name: "bench", transport: "webrtc" });
        const bytes = new Uint8Array(await (await fetch("/game.predict.wasm")).arrayBuffer());
        const module = await W.compilePredict(bytes);
        const me = net.state.players.get(net.sessionId);
        const rec = await new Predict(net).reconciler(me, {
          input: net.input, wasm: module, entityId: me[EID],
          
          world: (ctx) => ({ ...W.EMPTY_WORLD, server_time: ctx.serverTime }), smoothMs: 60,
        });
        const mags = [];
        let on = false;
        const note = () => { if (on && rec.lastCorrectionMag > 0) mags.push(rec.lastCorrectionMag); };
        net.afterState.push(note); net.afterAck.push(note);
        net.input.data.mx = 100; net.input.data.aim = Math.PI / 2;
        const frame = async (ms) => { const end = performance.now() + ms; while (performance.now() < end) { net.input.send(); await new Promise((r) => setTimeout(r, 1000 / 30)); } };
        await frame(1000);                       // warm the link and the clock up
        on = true;
        const c0 = rec.corrections, sent0 = net.raw.lastCommand ?? 0;
        await frame(${secs * 1000});
        on = false;
        mags.sort((a, b) => a - b);
        const out = { transport: "webrtc", corrections: rec.corrections - c0, one_step: mags.filter((m) => m >= 0.1 && m < 0.4).length,
          max: +(mags.at(-1) ?? 0).toFixed(3), median: +(mags[mags.length >> 1] ?? 0).toFixed(3), acked: net.ack.number, rtt: Math.round(net.raw.clockRoundTrip ?? -1) };
        net.raw.leave();
        return out;
      })()`,
    });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  } finally {
    try { cdp?.close(); } catch {}
    browser.kill("SIGKILL");
    await vite.close();
    await server.stop();
  }
}

async function udp() {
  const server = await startServer();
  try {
    const out = spawnSync(udpBin, [server.base.replace("http://", ""), String(secs + 1)], { encoding: "utf8", timeout: (secs + 30) * 1000 });
    if (out.status !== 0) throw new Error(`udp_netem failed: ${out.stderr}`);
    return JSON.parse(out.stdout.trim().split("\n").pop());
  } finally {
    await server.stop();
  }
}

const results = [];
if (only !== "udp") results.push(await (chrome ? webrtc() : Promise.reject(new Error("no Chrome"))));
if (only !== "webrtc") results.push(await udp());
for (const r of results) console.log("BENCH " + JSON.stringify({ label: process.env.BENCH_LABEL ?? "", secs, ...r, per2s: +(r.corrections * 2 / secs).toFixed(1) }));
process.exit(0);
