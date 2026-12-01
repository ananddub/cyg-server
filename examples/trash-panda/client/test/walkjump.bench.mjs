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
const only = "webrtc";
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
    "--disable-features=WebRtcHideLocalIpsWithMdns,IntensiveWakeUpThrottling,CalculateNativeWinOcclusion,TimerThrottlingForBackgroundTabs", "--disable-ipc-flooding-protection", "--autoplay-policy=no-user-gesture-required", "--allow-loopback-in-peer-connection",
    `http://127.0.0.1:${vitePort}/test/blank.html`,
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
    await call("Profiler.enable"); await call("Profiler.start");
    const r = await call("Runtime.evaluate", {
      awaitPromise: true, returnByValue: true,
      expression: `(async () => {
        const { NetRoom, EID } = await import("/src/net/CygNet.ts");
        const { Predict } = await import("/src/net/Predict.ts");
        const W = await import("/src/net/PredictWasm.ts");
        const net = await NetRoom.connect(${JSON.stringify(server.base)}, { name: "bench", transport: "${process.env.BENCH_TRANSPORT || "webrtc"}" });
        const bytes = new Uint8Array(await (await fetch("/game.predict.wasm")).arrayBuffer());
        const module = await W.compilePredict(bytes);
        const me = net.state.players.get(net.sessionId);
        const { sewerFlooded } = await import("/src/shared/sewer.ts");
        const { CAR_TYPES } = await import("/src/shared/constants.ts");
        let lastRec = null;
        // the game worldSnapshot, minus what a bare walk never meets: cars near us as the room has them (sampled), loot, lidless bins
        const worldNow = (serverTime) => {
          const mx = lastRec?.state.x ?? me.x, mz = lastRec?.state.z ?? me.z;
          const near = (x, z, r) => (x - mx) ** 2 + (z - mz) ** 2 <= r * r;
          const cars = [];
          for (const c of net.state.cars.values()) {
            if (!c.active) continue;
            const f = (k) => net.sampleAt(c, k, undefined, true) ?? c[k];
            const x = f("x"), z = f("z");
            if (!near(x, z, 30)) continue;
            const t = CAR_TYPES[c.kind];
            cars.push({ id: c.id, kind: c.kind, flags: (c.driver !== "" ? 1 : 0) | (c.state === 2 ? 2 : 0), x, z, yaw: f("yaw"), vx: f("vx"), vz: f("vz"), half_w: t.halfW, half_l: t.halfL, roof: t.roof });
          }
          cars.sort((a, b) => (a.x - mx) ** 2 + (a.z - mz) ** 2 - ((b.x - mx) ** 2 + (b.z - mz) ** 2));
          const pickups = [];
          for (const [id, pk] of net.state.pickups) { if (!pk.active || !near(pk.x, pk.z, 12)) continue; pickups.push({ id: Number(id), kind: pk.kind, flags: pk.carrier ? 1 : 0, x: pk.x, y: pk.y, z: pk.z }); }
          const blocked = []; for (const [k, b] of net.state.bins) if (b.lidOff) blocked.push(Number(k));
          return { ...W.EMPTY_WORLD, server_time: serverTime, hp_full: me.hp >= 100 ? 1 : 0, frozen: net.state.round.goAt > 0 && serverTime < net.state.round.goAt ? 1 : 0, flooded: sewerFlooded(net.state.round) ? 1 : 0, cars: cars.slice(0, 16), pickups: pickups.slice(0, 32), blocked_bins: blocked.slice(0, 16) };
        };
        const rec = await new Predict(net).reconciler(me, {
          input: net.input, wasm: module, entityId: me[EID],
          
          world: (ctx) => worldNow(ctx.serverTime), smoothMs: 60,
        });
        lastRec = rec;
        ${process.env.BENCH_LEGACY_DISPLAY ? `rec.display = function (field) { // the extrapolating display() of the build under test
          const v = this.state[field], a = this.alpha, p = this.prevP, c = this.curP;
          const near = Math.hypot(c.x - p.x, c.y - p.y, c.z - p.z) < 4;
          if (field === "x" || field === "y" || field === "z") return v + (near ? (c[field] - p[field]) * a : 0) + this.off[field];
          return v;
        };` : ""}
        const perTick = new Map(); let backwards = 0, lastT = -1; net.afterState.push(() => { const t = net.raw.stateTime?.tick; if (t === undefined) return; perTick.set(t, (perTick.get(t) ?? 0) + 1); if (t < lastT) backwards++; lastT = Math.max(lastT, t); });
        let snap = null; const keys = ["x","y","z","vx","vy","vz","grounded","coyote","timer","mode"]; const take = () => Object.fromEntries(keys.map((k) => [k, +(+rec.state[k]).toFixed(2)])); 
        const predict = rec.__predict;
        const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
        const frames = [];
        let tag = ""; const sentLog = []; let sendMs = 0, workMs = 0;
        // the game's loop: Predict.tick -> n sends -> read display
        const P = (await import("/src/net/Predict.ts"));
        const pred = new P.Predict(net);
        pred.recon = rec;
        const drive = async (ms, setInput) => {
          const end = performance.now() + ms;
          while (performance.now() < end) {
            const now = performance.now();
            const w0 = performance.now(); setInput(now); snap = take();
            const n = pred.tick(now);
            const ts0 = performance.now(); for (let i = 0; i < n; i++) { net.input.send(); sentLog.push([net.raw.pendingCommands.at(-1)?.number, +rec.state.y.toFixed(2), +rec.state.vy.toFixed(1), rec.state.grounded ? 1 : 0, net.input.data.jump ? 1 : 0, Math.round(performance.now())]); } sendMs += performance.now() - ts0;
            workMs += performance.now() - w0; frames.push({ t: now, tag, x: rec.display("x"), y: rec.display("y"), z: rec.display("z"), sy: rec.state.y, vy: rec.state.vy, g: rec.state.grounded, off: Math.hypot(rec.off.x, rec.off.y, rec.off.z) });
            do { await new Promise((r) => { const mc = new MessageChannel(); mc.port1.onmessage = () => r(); mc.port2.postMessage(0); }); } while (performance.now() - now < 1000 / 60);
          }
        };
        net.input.data.aim = Math.PI / 2;
        await drive(1500, () => { net.input.data.mx = 0; net.input.data.mz = 0; });
        let t0 = performance.now(); const c0 = rec.corrections;
        const mags = [];
        const corr = []; const note = () => { if (rec.lastCorrectionMag > 0) { const after = take(); const diff = {}; for (const k of keys) if (snap && snap[k] !== after[k]) diff[k] = [snap[k], after[k]]; mags.push(rec.lastCorrectionMag); corr.push([worldNow(0).cars.length,Math.round(performance.now() - t0), tag, +rec.lastCorrectionMag.toFixed(3), +rec.state.y.toFixed(2), +rec.state.vy.toFixed(1), rec.state.grounded, net.input.data.jump, net.input.data.mx, diff]); } };
        net.afterState.push(note); net.afterAck.push(note);
        let hookMs = 0, hookN = 0; for (const l of [net.afterState, net.afterAck]) { const orig = l.slice(); l.length = 0; for (const f of orig) l.push(() => { const t = performance.now(); f(); hookMs += performance.now() - t; hookN++; }); }
        const y0 = rec.state.y;
        let jumpUntil = 0, nextJump = 0;
        tag = "walk";
        // 5 s of walking: forward, stop, forward, turn; 3 jumps (150 ms held, like the game), one standing, two running
        t0 = performance.now();
        await drive(${secs * 1000}, (now) => {
          const s = (now - t0) / 1000;
          const run = ${process.env.BENCH_STAND ? "false" : "true"} && s < 1.5 || (${process.env.BENCH_STAND ? "false" : "true"} && ((s > 2.0 && s < 4.2) || s > 4.5));
          net.input.data.mx = run ? (s > 3.3 ? 70 : 100) : 0;
          net.input.data.mz = run && s > 3.3 && s < 4.2 ? 70 : 0;
          if (${process.env.BENCH_NOJUMP ? "false" : "true"} && ((s > 1.2 && nextJump === 0) || (s > 2.8 && nextJump === 1) || (s > 3.6 && nextJump === 2))) { nextJump++; jumpUntil = now + 150; tag = "jump" + nextJump; }
          net.input.data.aim = Math.PI / 2 + (s > 2.0 ? Math.sin((s - 2.0) * 3) * 1.2 : 0); // turning while strafing
          net.input.data.jump = now < jumpUntil;
          if (rec.state.vy > 4 && !rec.state.grounded) jumpUntil = 0;
        });
        tag = "";
        mags.sort((a, b) => a - b);
        // pop metrics over the display path: frame deltas that go against the heading, and dips under the ground
        let stalls = 0; const events = []; let crawl = 0, stair = 0, moving = 0, reversals = 0, worst = 0, minDy = 0, worstFrame = 0, jerk = 0;
        for (let i = 2; i < frames.length; i++) {
          const a = frames[i - 2], b = frames[i - 1], c = frames[i];
          if (c.t - b.t > 30 || b.t - a.t > 30) { stalls++; continue; } // a hitch of the headless page itself, not the display
          const d1 = [b.x - a.x, b.y - a.y, b.z - a.z], d2 = [c.x - b.x, c.y - b.y, c.z - b.z];
          const dot = d1[0] * d2[0] + d1[1] * d2[1] + d1[2] * d2[2];
          const m1 = Math.hypot(...d1), m2 = Math.hypot(...d2);
          if (dot < 0 && m1 > 0.01 && m2 > 0.01) { reversals++; worst = Math.max(worst, Math.min(m1, m2)); }
          worstFrame = Math.max(worstFrame, m2); if (m2 > 0.35 || (dot < 0 && m1 > 0.01 && m2 > 0.01)) events.push([Math.round(c.t - frames[0].t), "dt" + Math.round(c.t - b.t), c.tag, +m2.toFixed(3), +(c.y - y0).toFixed(3), dot < 0 ? "REV" : "big"]);
          { const h1 = Math.hypot(d1[0], d1[2]), h2 = Math.hypot(d2[0], d2[2]); if (h1 > 0.04) { moving++; if (h2 < h1 * 0.3) crawl++; if (h2 > h1 * 2 || h1 > h2 * 2) stair++; } } // horizontal: crawl = a frame step < 30% of the last, stair = 2x alternation
          jerk = Math.max(jerk, Math.abs(m2 - m1));
          minDy = Math.min(minDy, c.y - y0);
        }
        const out = { transport: "webrtc", corrections: rec.corrections - c0, one_step: mags.filter((m) => m >= 0.1 && m < 0.4).length,
          max: +(mags.at(-1) ?? 0).toFixed(3), median: +(mags[mags.length >> 1] ?? 0).toFixed(3), reversals, worstReversalM: +worst.toFixed(3), minYUnderGround: +minDy.toFixed(3), movingFrames: moving, crawlFrames: crawl, stairFrames: stair, maxFrameStepM: +worstFrame.toFixed(3),  sent: sentLog, corr, framesPerTick: [...new Set([...perTick.values()])].sort(), multi: [...perTick.values()].filter((v) => v > 1).length, ticks: perTick.size, backwards, stalls, events: events.slice(0, 12), sendMs: Math.round(sendMs), workMs: Math.round(workMs), hookMs: Math.round(hookMs), hookN, maxFrameJerkM: +jerk.toFixed(3), peakY: +(frames.reduce((m, f) => Math.max(m, f.y), -1e9) - y0).toFixed(2), frames: frames.length, acked: net.ack.number, rtt: Math.round(net.raw.clockRoundTrip ?? -1) };
        net.raw.leave();
        return out;
      })()`,
    });
    const prof = (await call("Profiler.stop")).profile;
    const self = new Map(); const byId = new Map(prof.nodes.map((n) => [n.id, n]));
    const dts = prof.timeDeltas; prof.samples.forEach((id, i) => { const n = byId.get(id); const k = n.callFrame.functionName + " " + n.callFrame.url.split("/").slice(-2).join("/") + ":" + n.callFrame.lineNumber; self.set(k, (self.get(k) ?? 0) + dts[i] / 1000); });
    if (process.env.BENCH_PROF) console.error([...self].sort((a, b) => b[1] - a[1]).slice(0, 8).map(([k, v]) => Math.round(v) + "ms " + k).join("\n"));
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
