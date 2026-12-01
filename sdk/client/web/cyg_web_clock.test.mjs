// cyg-web's local clock (`nowMs`, behind serverTime / renderTime): monotonic with sub-ms resolution,
// not the integer-ms wall clock (which made renderTime advance in 16/17 ms steps at 60 Hz).
//
//   node --test --test-force-exit sdk/client/web/cyg_web_clock.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";

import init, { nowMs } from "./pkg/cyg_web.js";

const root = fileURLToPath(new URL("../../../", import.meta.url));

describe("cyg-web monotonic clock", () => {
  before(async () => {
    await init(readFileSync(join(root, "sdk/client/web/pkg/cyg_web_bg.wasm")));
  });

  test("sub-millisecond and never goes backwards", () => {
    const samples = [];
    const end = performance.now() + 50;
    while (performance.now() < end) samples.push(nowMs());
    assert.ok(samples.length > 100);
    for (let i = 1; i < samples.length; i++) assert.ok(samples[i] >= samples[i - 1], `step back at ${i}`);
    assert.ok(samples.some((t) => t !== Math.floor(t)), "fractional milliseconds");
    assert.ok(new Set(samples.map((t) => t.toFixed(3))).size > 500, "resolves far finer than 1 ms (50 ms holds > 500 distinct microsecond values)");
  });

  test("tracks performance.now() one-to-one, and ignores the wall clock stepping", () => {
    nowMs();
    const d0 = nowMs() - performance.now();
    const realNow = Date.now;
    try {
      Date.now = () => 1_000; // an NTP step / a frozen or integer-ms wall clock
      const d1 = nowMs() - performance.now();
      assert.ok(Math.abs(d1 - d0) < 0.5, `offset to performance.now() drifted ${d1 - d0} ms`);
    } finally {
      Date.now = realNow;
    }
  });

  test("a 60 Hz frame loop sees frame-accurate deltas, not 16/17 ms integer steps", () => {
    const deltas = [];
    let last = nowMs(), next = performance.now();
    while (deltas.length < 30) {
      next += 1000 / 60;
      while (performance.now() < next);
      const t = nowMs();
      deltas.push(t - last);
      last = t;
    }
    const mean = deltas.reduce((a, b) => a + b, 0) / deltas.length;
    const sd = Math.sqrt(deltas.reduce((a, b) => a + (b - mean) ** 2, 0) / deltas.length);
    assert.ok(Math.abs(mean - 1000 / 60) < 0.5, `mean ${mean}`);
    assert.ok(sd < 0.4, `delta sd ${sd} ms (integer-ms clock gives ~0.47)`);
  });
});
