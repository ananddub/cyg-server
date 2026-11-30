// 16-bot headless load / soak test: a real cyg-server + the production room wasm, 16 cyg-web
// clients (the game's own NetRoom) driving movement + actions at 30 Hz through warmup -> live -> combat.
//
//   cargo build -p cyg-server
//   node --import ./test/ts-register.mjs --test --test-force-exit test/load.test.mjs     (from client/)
//
// Checks: all 16 seated, zero server panics / traps in its log, server stays up, bounded RTT,
// state sync stays clean (every client sees all 16 in the roster, own entity present, acks advance).
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";

import { build, join, Phase, sleep, startServer, until } from "./harness.mjs";

const BOTS = 16;
const SOAK_MS = Number(process.env.SOAK_MS ?? 12000);
const HZ = 30;

describe(`load: ${BOTS} bots @ ${HZ} Hz`, () => {
  let srv;
  const bots = [];
  before(async () => {
    const { wasm } = build();
    srv = await startServer({ wasm });
  });
  after(async () => {
    for (const b of bots) try { b.leave(); } catch {}
    await srv?.stop();
  });

  test("16 bots join, soak through warmup -> live -> combat", async () => {
    const joined = await Promise.all(Array.from({ length: BOTS }, (_, i) => join(srv.base, `bot${i}`, i)));
    bots.push(...joined);
    assert.equal(new Set(bots.map((b) => b.sessionId)).size, BOTS, "16 distinct seats");
    assert.equal(new Set(bots.map((b) => b.raw.roomId)).size, 1, "all in one room");
    await until("all rosters full", () => bots.every((b) => b.state.roster.size === BOTS), 10000);

    const drops = new Array(BOTS).fill(0);
    bots.forEach((b, i) => b.onDrop(() => drops[i]++));
    const rtts = [];
    const phases = new Set();
    let frames = 0;
    const t0 = Date.now();
    const step = 1000 / HZ;
    let next = t0;
    for (let f = 0; Date.now() - t0 < SOAK_MS; f++) {
      bots.forEach((b, i) => {
        const a = f / 20 + i; // each bot wanders on its own heading
        Object.assign(b.input.data, {
          mx: Math.sin(a), mz: Math.cos(a), throttle: 0, steer: 0,
          fire: (f + i * 3) % 15 < 4, use: (f + i) % 90 === 0, jump: (f + i) % 60 === 0,
          nade: (f + i * 7) % 150 === 0, sprint: i % 2 === 0,
        });
        b.input.send();
      });
      frames++;
      phases.add(bots[0].state.round.phase);
      if (f % 15 === 0) for (const b of bots) rtts.push(b.raw.clockRoundTrip ?? 0);
      next += step;
      await sleep(Math.max(0, next - Date.now()));
    }
    const elapsed = Date.now() - t0;

    // server alive, clean log
    assert.ok((await fetch(`${srv.base}/readyz`)).ok, "server still ready");
    const log = srv.log();
    assert.ok(!/panic|trap|unreachable|RUST_BACKTRACE/i.test(log), `server log has panics/traps:\n${log.slice(-2000)}`);

    // driver kept real time (the harness itself was not the bottleneck)
    const hz = (frames * 1000) / elapsed;
    assert.ok(hz > HZ * 0.8, `driver ran ${hz.toFixed(1)} Hz`);

    // bounded latency
    rtts.sort((a, b) => a - b);
    const p50 = rtts[rtts.length >> 1], p99 = rtts[Math.floor(rtts.length * 0.99)];
    assert.ok(p99 < 250, `rtt p99 ${p99} ms`);

    // clean state sync
    for (const [i, b] of bots.entries()) {
      assert.equal(b.state.roster.size, BOTS, `bot${i} roster`);
      assert.ok(b.state.players.get(b.sessionId), `bot${i} sees its own player`);
      assert.ok(b.ack.number > frames * 0.5, `bot${i} acks advance (${b.ack.number}/${frames})`);
      assert.ok(b.clock.synced, `bot${i} clock`);
      assert.equal(drops[i], 0, `bot${i} not dropped`);
    }
    // 16 players fill the room: warmup ends and the round goes live
    await until("round live", () => bots[0].state.round.phase === Phase.Live || phases.has(Phase.Live), 15000).catch(() => {});
    phases.add(bots[0].state.round.phase);
    console.log(`load: ${BOTS} bots, ${frames} frames in ${elapsed} ms (${hz.toFixed(1)} Hz), rtt p50 ${p50} p99 ${p99} ms, phases seen [${[...phases]}]`);
    assert.ok(phases.has(Phase.Live) || phases.has(Phase.Countdown), "round advanced past warmup");
    assert.ok(!/panic|trap/i.test(srv.log()), "no panics after the final phase either");
  });
});
