// Live probe: get run over by the timetable train and measure how hard the prediction is corrected.
// Trains are a pure function of the input's reckon stamp, so a stamp that jitters (raw arrival time) makes
// the client and the server disagree on the very tick the car touches her: a rollback of metres.
import assert from "node:assert/strict";
import { after, before, describe, test } from "node:test";

import { Predict } from "../src/net/Predict.ts";
import { compilePredict, EMPTY_WORLD } from "../src/net/PredictWasm.ts";
import { TRACK_LENGTH, trackPoint, trainHead } from "../src/shared/train.ts";
import { EID } from "../src/net/CygNet.ts";
import { build, join, Mode, Phase, predictWasm, sleep, startServer, until } from "./harness.mjs";

const me = (net) => net.state.players.get(net.sessionId);

describe("train collision probe", () => {
  let srv, A, B;
  const tp = (net, x, z) => net.raw.msg.DbgTp({ x, z, y: 0, yaw: 0, with_yaw: false });
  before(async () => {
    const { wasm } = build({ dev: true });
    srv = await startServer({ wasm });
    // Create the room after the server clock has advanced.
    await sleep(Number(process.env.PREWAIT ?? 3000));
    A = await join(srv.base, "Ann", 0, { checkSchema: false });
    B = await join(srv.base, "Ben", 0, { checkSchema: false });
    await until("live", () => A.state.round.phase === Phase.Live && B.state.round.phase === Phase.Live, 15000);
  });
  after(async () => {
    A?.leave();
    B?.leave();
    await srv?.stop();
  });

  test("train run-overs produce small prediction corrections", async () => {
    const module = await compilePredict(predictWasm());
    const predict = new Predict(A);
    const rec = await predict.reconciler(me(A), {
      input: A.input, wasm: module, entityId: me(A)[EID],
      
      world: (ctx) => ({ ...EMPTY_WORLD, server_time: ctx.serverTime }),
      smoothMs: 60,
    });
    let measurement;
    let seen = rec.corrections;
    const recordCorrection = () => {
      if (rec.corrections === seen) return;
      seen = rec.corrections;
      if (!measurement) return;
      const magnitude = rec.lastCorrectionMag;
      measurement.maxCorrection = Math.max(measurement.maxCorrection, magnitude);
      if (magnitude > 0.05) {
        measurement.sum += magnitude;
        measurement.bigCorrections++;
      }
    };
    // Run after the reconciler so back-to-back state and ack callbacks each get counted.
    A.afterState.push(recordCorrection);
    A.afterAck.push(recordCorrection);
    try {
      const results = [];
      const point = { x: 0, z: 0, dx: 0, dz: 0 };
      const inputInterval = 1000 / 30;
      const sendInput = async () => {
        A.input.send();
        await sleep(inputInterval);
      };

      for (let rep = 0; rep < 4; rep++) {
        // Pick a spot on the south straight that a train nose will reach soon.
        const now = A.clock.serverNow();
        let spot;
        for (let lead = 3500; lead < 40000 && spot === undefined; lead += 250) {
          for (const train of [0, 1]) {
            const s = ((trainHead(train, now + lead) % TRACK_LENGTH) + TRACK_LENGTH) % TRACK_LENGTH;
            if (s > 40 && s < 190) {
              spot = s;
              break;
            }
          }
        }
        assert.ok(spot !== undefined, "found an approaching train on the south straight");
        trackPoint(spot, point);
        const x = point.x;
        const z = point.z + 0.3;
        tp(A, x, z);
        for (let i = 0; i < 25; i++) await sendInput();
        await until("teleport landed", () => {
          const player = me(A);
          return Math.hypot(player.x - x, player.z - z) < 1.5
            && Math.hypot(rec.state.x - player.x, rec.state.z - player.z) < 0.5;
        }, 3000);

        const start = Date.now();
        measurement = { maxCorrection: 0, bigCorrections: 0, sum: 0 };
        let hitAt = 0;
        while (Date.now() - start < 20000) {
          await sendInput();
          if (!hitAt && (me(A).mode === Mode.Knocked || rec.state.mode === Mode.Knocked)) {
            hitAt = Date.now();
          }
          if (hitAt && Date.now() - hitAt > 3000) break;
        }
        results.push({ hit: !!hitAt, ...measurement });
        measurement = undefined;
        await sleep(300);
      }

      console.log("Train collision probe", JSON.stringify(results));
      const hits = results.filter((result) => result.hit);
      assert.ok(hits.length >= 2, `expected at least two train hits, saw ${hits.length}/4`);
      for (const hit of hits) {
        assert.ok(hit.sum < 3, `expected under 3 m of correction per hit: ${JSON.stringify(hit)}`);
        assert.ok(hit.bigCorrections <= 6, `expected at most six corrections over 5 cm per hit: ${JSON.stringify(hit)}`);
      }
    } finally {
      A.afterState.splice(A.afterState.indexOf(recordCorrection), 1);
      A.afterAck.splice(A.afterAck.indexOf(recordCorrection), 1);
      rec.dispose();
    }
  });
});
