// Real browser (headless Chrome) -> real cyg-server over WebRTC data channels, through the client's
// own `NetRoom` adapter (served by vite). Skipped when Chrome is not installed.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";
import { createServer } from "vite";

import { build, sleep, startServer, until } from "./harness.mjs";
const chrome = process.env.CHROME_BIN || ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"].find(existsSync);

describe("trash panda over WebRTC (headless Chrome)", { skip: !chrome && "no Chrome" }, () => {
  let server, vite, browser, cdp, nextId = 0;
  const pending = new Map();

  const call = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject });
      cdp.send(JSON.stringify({ id, method, params }));
    });
  const evaluate = async (expression) => {
    const r = await call("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };

  before(async () => {
    build();
    server = await startServer();
    vite = await createServer({ root: new URL("..", import.meta.url).pathname, server: { port: 0, host: "127.0.0.1" }, logLevel: "error" });
    await vite.listen();
    const vitePort = vite.httpServer.address().port;
    const debugPort = 9300 + Math.floor(Math.random() * 500);
    browser = spawn(chrome, [
      "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows", `--remote-debugging-port=${debugPort}`,
      `--user-data-dir=${mkdtempSync(join(tmpdir(), "tp-chrome-"))}`,
      // loopback host candidates instead of mDNS names, which the server cannot resolve
      "--disable-features=WebRtcHideLocalIpsWithMdns",
      "--allow-loopback-in-peer-connection",
      `http://127.0.0.1:${vitePort}/`,
    ], { stdio: "ignore" });
    const target = await until("chrome", async () => {
      const list = await fetch(`http://127.0.0.1:${debugPort}/json`).then((r) => r.json(), () => []);
      return list.find((t) => t.type === "page");
    }, 15_000, 100);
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
    await call("Emulation.setFocusEmulationEnabled", { enabled: true }); // a hidden tab throttles its timers to 1 Hz
    await sleep(500);
  });

  after(async () => {
    try { cdp?.close(); } catch {}
    browser?.kill("SIGKILL");
    await vite?.close();
    await server?.stop();
  });

  it("joins, gets state, sends commands and round-trips pings over RTCDataChannels", async () => {
    const result = await evaluate(`(async () => {
      const m = await import("/src/net/CygNet.ts");
      const net = await m.NetRoom.connect(${JSON.stringify(server.base)}, { name: "rtc", transport: "webrtc" });
      const raw = net.raw;
      const rtt = await new Promise((r) => raw.ping(r));
      let sent = 0;
      for (let i = 0; i < 15; i++) { if (net.input.send() !== undefined) sent++; await new Promise((r) => setTimeout(r, 33)); }
      return { transport: raw.transport, players: net.state.players.size, me: net.state.players.has(net.sessionId), sent, rtt, patches: net.stats.patches, ack: net.ack.number, serverTime: raw.serverTime };
    })()`);
    console.log("browser result", result);
    assert.equal(result.transport, "webrtc");
    assert.ok(result.me, "own player in state over WebRTC");
    assert.ok(result.sent > 10 && result.patches > 0);
    assert.ok(result.rtt >= 0);
    assert.ok(result.ack > 0, "commands acknowledged over the data channels");
    assert.ok(typeof result.serverTime === "number");
  });

  it("auto picks WebRTC, and ws stays available", async () => {
    const result = await evaluate(`(async () => {
      const m = await import("/src/net/CygNet.ts");
      const a = await m.NetRoom.connect(${JSON.stringify(server.base)}, { name: "auto" });
      const w = await m.NetRoom.connect(${JSON.stringify(server.base)}, { name: "ws", transport: "ws" });
      const out = { auto: a.raw.transport, ws: w.raw.transport };
      a.raw.leave(); w.raw.leave();
      return out;
    })()`);
    assert.deepEqual(result, { auto: "webrtc", ws: "ws" });
  });
});
