// `PoseSmoother`: the critically-damped follower every predicted entity is drawn with.
//
//   node --test --test-force-exit sdk/client/web/smooth.test.mjs
import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { FOLLOW_MS, PoseSmoother, wrapPi } from "./smooth.js";

const sm = (o = {}) => new PoseSmoother({ channels: ["x", "y", "z", "yaw"], angles: ["yaw"], ...o });
const pose = (s, prev, cur) => {
  s.prev = { x: 0, y: 0, z: 0, yaw: 0, ...prev };
  s.cur = { x: 0, y: 0, z: 0, yaw: 0, ...cur };
};
/** Drive `poses` at two 60 fps frames per 30 Hz step; the drawn `field` per frame. */
function drive(s, poses, field) {
  const out = [];
  for (let i = 1; i < poses.length; i++) {
    for (const a of [0, 0.5]) {
      pose(s, poses[i - 1], poses[i]);
      s.setAlpha(a);
      out.push(s.display(field, 0));
    }
  }
  return out;
}

describe("PoseSmoother", () => {
  test("wrapPi is the shortest signed arc", () => {
    assert.ok(Math.abs(wrapPi(3 * Math.PI) - Math.PI) < 1e-9 || Math.abs(wrapPi(3 * Math.PI) + Math.PI) < 1e-9);
    assert.ok(Math.abs(wrapPi(0.5)) - 0.5 < 1e-12);
    assert.ok(Math.abs(wrapPi(-3.5) - (2 * Math.PI - 3.5)) < 1e-9);
  });

  test("the first draw is the extrapolated target, steady motion trails it by a short lag, smoothly", () => {
    const s = sm();
    pose(s, { x: 10 }, { x: 10.2 });
    s.setAlpha(0.5);
    assert.ok(Math.abs(s.display("x", 0) - 10.3) < 1e-9);
    const xs = drive(sm(), Array.from({ length: 60 }, (_, i) => ({ x: i * 0.2 })), "x").slice(20);
    for (let i = 1; i < xs.length; i++) assert.ok(Math.abs(xs[i] - xs[i - 1] - 0.1) < 0.005, `no stair-stepping at ${i}`);
    assert.equal(FOLLOW_MS, 30);
  });

  test("a stop rounds its overshoot off without snapping back", () => {
    const xs = drive(sm(), Array.from({ length: 30 }, (_, i) => ({ x: Math.min(i, 15) * 0.2 })), "x").slice(24);
    for (let i = 1; i < xs.length; i++) assert.ok(xs[i] - xs[i - 1] > -0.02, `reversed at ${i}`);
    assert.ok(Math.abs(xs[xs.length - 1] - 3) < 0.05);
  });

  test("a landing never dips under min(prev.y, cur.y)", () => {
    const ys = [0, 0.3, 0.55, 0.7, 0.75, 0.7, 0.55, 0.3, 0, 0, 0, 0];
    for (const v of drive(sm(), ys.map((y) => ({ y })), "y")) assert.ok(v >= -1e-9, `y ${v}`);
    assert.equal(sm({ floor: null }).floor, null);
  });

  test("facings take the short way across the seam", () => {
    const poses = Array.from({ length: 20 }, (_, i) => ({ yaw: wrapPi(3.0 + i * 0.1) }));
    const ys = drive(sm(), poses, "yaw");
    for (let i = 1; i < ys.length; i++) assert.ok(Math.abs(wrapPi(ys[i] - ys[i - 1])) < 0.1, `yaw jump at ${i}`);
  });

  test("a teleport-sized step snaps; a frame change snaps the local channels", () => {
    const s = sm();
    pose(s, { x: 10 }, { x: 10.2 });
    s.setAlpha(0.5);
    s.display("x", 0);
    pose(s, { x: 50 }, { x: 50.2 });
    s.setAlpha(0.5);
    assert.ok(Math.abs(s.display("x", 0) - 50.3) < 1e-9);

    const l = new PoseSmoother({ channels: ["x", "y", "z", "lx"], local: ["lx"], frame: ["mode"] });
    l.prev = { x: 0, y: 0, z: 0, lx: 1, mode: 1 };
    l.cur = { x: 0, y: 0, z: 0, lx: 1.2, mode: 1 };
    l.setAlpha(0.5);
    l.display("lx", 0);
    l.prev = { x: 0, y: 0, z: 0, lx: 4.8, mode: 0 };
    l.cur = { x: 0, y: 0, z: 0, lx: 5, mode: 0 };
    l.setAlpha(0.6);
    assert.ok(Math.abs(l.display("lx", 0) - 5.12) < 1e-9, "snapped to the new frame's target");
  });

  test("smooth: false draws the plain extrapolated target and still carries the owed offset", () => {
    const s = sm({ smooth: false });
    pose(s, { x: 1 }, { x: 1.2 });
    s.off.x = 0.3;
    s.setAlpha(0.5);
    assert.ok(Math.abs(s.display("x", 0) - 1.6) < 1e-9);
    assert.equal(s.display("hp", 77), 77, "channels it doesn't smooth pass through");
  });

  test("owe() eases small corrections away and snaps teleport-sized ones; decay shrinks the offset", () => {
    const s = sm();
    assert.equal(s.owe([0.5, 0, 0]), 0.5);
    assert.equal(s.off.x, 0.5);
    s.decay(60);
    assert.ok(Math.abs(s.off.x - 0.5 * Math.exp(-1)) < 1e-9);
    s.owe([10, 0, 0]);
    assert.equal(s.off.x, 0);
  });

  test("rebuild carries prev with a server correction so the extrapolation keeps its velocity", () => {
    const s = sm();
    s.cur = { x: 1, y: 0, z: 0, yaw: 0 };
    s.prev = { x: 0.8, y: 0, z: 0, yaw: 0 };
    s.rebuild({ x: 3, y: 0, z: 0, yaw: 0 }, false);
    assert.ok(Math.abs(s.prev.x - 2.8) < 1e-9 && s.cur.x === 3);
    s.rebuild({ x: 3.2, y: 0, z: 0, yaw: 0 }, true);
    assert.ok(Math.abs(s.prev.x - 2.8) < 1e-9, "a step leaves prev to `commit`");
  });
});

describe("PoseSmoother.pose", () => {
  test("reads the whole pose in one call, equal to display() per channel, into a reused object", () => {
    for (const smooth of [true, false]) {
      const s = new PoseSmoother({ channels: ["x", "y", "yaw"], angles: ["yaw"], smooth });
      const out = {};
      for (let i = 0; i < 20; i++) {
        const state = { x: i * 0.2, y: 1 + (i % 3) * 0.1, yaw: Math.PI - 0.05 + i * 0.01 };
        const before = s.cur;
        s.rebuild(state, false);
        s.commit({ ...before });
        s.setAlpha(0.5);
        s.decay(16);
        const got = s.pose(state, out);
        assert.equal(got, out, "reuses the caller's object");
        for (const k of ["x", "y", "yaw"]) assert.equal(got[k], s.display(k, state[k]), `${k} @${i} smooth=${smooth}`);
      }
    }
  });

  test("channels that are not smoothed come back raw, and `fields` limits what is read", () => {
    const s = new PoseSmoother({ channels: ["x"], frame: ["mode"] });
    s.rebuild({ x: 1, mode: 2, other: 7 }, false);
    const out = s.pose({ x: 1, mode: 2, other: 7 }, {}, ["x", "other"]);
    assert.deepEqual(Object.keys(out), ["x", "other"]);
    assert.equal(out.other, 7);
  });
});
