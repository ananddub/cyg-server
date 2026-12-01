// Own-player drawing and remote output smoothing, without a server: the pieces are driven directly.
import assert from "node:assert/strict";
import { describe, test } from "node:test";

import { EID, KIND, NetRoom } from "../src/net/CygNet.ts";
import { Predict, Reconciler } from "../src/net/Predict.ts";
import { PoseSmoother } from "../../../../sdk/client/web/smooth.js";

/** A reconciler with a scripted pose history (no wasm): `prev` -> `cur`, `alpha` of a step elapsed. */
const POSE = {
  channels: ["x", "y", "z", "yaw", "lx", "ly", "lz", "lyaw"],
  angles: ["yaw", "lyaw"],
  local: ["lx", "ly", "lz", "lyaw"],
  frame: ["mode", "veh"],
};
function rec(prev, cur, alpha, off = { x: 0, y: 0, z: 0 }) {
  const r = Object.create(Reconciler.prototype);
  const full = (p) => ({ x: 0, y: 0, z: 0, yaw: 0, lx: 0, ly: 0, lz: 0, lyaw: 0, mode: 0, veh: 0, ...p });
  r.pose = new PoseSmoother(POSE);
  r.state = full(cur);
  r.pose.prev = full(prev);
  r.pose.cur = full(cur);
  Object.assign(r.pose.off, off);
  r.pose.fKeys = [full(cur).mode, full(cur).veh];
  r.setAlpha(alpha);
  return r;
}
/** Script the pose the reconciler draws from (what a step / rebuild leaves in `pose`). */
function put(r, prev, cur) {
  r.pose.prev = { ...r.pose.cur, ...prev };
  r.pose.cur = { ...r.pose.cur, ...cur };
  r.state = r.pose.cur;
}

/** Drive a reconciler along `poses` (one per 30 Hz step, 2 frames of 60 fps each): the drawn `field` per frame. */
function drive(poses, field, { y = false } = {}) {
  const r = rec(poses[0], poses[1], 0);
  const out = [];
  for (let i = 1; i < poses.length; i++) {
    for (const a of [0, 0.5]) {
      put(r, poses[i - 1], poses[i]);
      r.setAlpha(a);
      out.push(r.display(field));
    }
  }
  return out;
}

describe("own player drawing: vector-wise critically-damped follower", () => {
  const prev = { x: 10, y: 0, z: 0, yaw: 0 };
  const cur = { x: 10.2, y: 0, z: 0, yaw: 0.1 };

  test("first draw is the target (cur + (cur - prev) * alpha); steady motion converges to it with a short lag", () => {
    assert.ok(Math.abs(rec(prev, cur, 0).display("x") - cur.x) < 1e-9);
    assert.ok(Math.abs(rec(prev, cur, 0.5).display("x") - 10.3) < 1e-9);
    const poses = Array.from({ length: 40 }, (_, i) => ({ x: i * 0.2, y: 0, z: 0, yaw: 0 }));
    const xs = drive(poses, "x");
    const last = xs.length - 1, target = poses[39].x + 0.1;
    assert.ok(xs[last] <= target + 1e-9 && target - xs[last] < 0.2 * 1.5, `lag ${target - xs[last]}`);
  });

  test("steady run is smooth at 60 fps: constant per-frame step, no 30 fps stair-stepping", () => {
    const xs = drive(Array.from({ length: 60 }, (_, i) => ({ x: i * 0.2, y: 0, z: 0, yaw: 0 })), "x").slice(20);
    const d = xs.slice(1).map((v, i) => v - xs[i]);
    for (const s of d) assert.ok(Math.abs(s - 0.1) < 0.005, `step ${s}`);
  });

  test("a turn / strafe (an axis reversing while another keeps going) never crawls, stalls or runs backwards on the other axes", () => {
    // z keeps going, x reverses at step 20
    const poses = Array.from({ length: 50 }, (_, i) => ({ x: i < 20 ? i * 0.2 : 4 - (i - 20) * 0.2, y: 0, z: i * 0.2, yaw: 0 }));
    const zs = drive(poses, "z").slice(10);
    for (let i = 1; i < zs.length; i++) assert.ok(zs[i] - zs[i - 1] > 0.08, `z stalled at ${i}: ${zs[i] - zs[i - 1]}`);
    // x settles smoothly through the reversal: bounded frame-to-frame change, no jumps
    const xs = drive(poses, "x").slice(10);
    for (let i = 1; i < xs.length; i++) assert.ok(Math.abs(xs[i] - xs[i - 1]) <= 0.11, `x jump at ${i}`);
  });

  test("a stop does not snap back: the overshoot is rounded off monotonically", () => {
    const poses = Array.from({ length: 30 }, (_, i) => ({ x: Math.min(i, 15) * 0.2, y: 0, z: 0, yaw: 0 }));
    const xs = drive(poses, "x").slice(24);
    for (let i = 1; i < xs.length; i++) assert.ok(xs[i] - xs[i - 1] > -0.02, `reversed at ${i}`);
    assert.ok(Math.abs(xs[xs.length - 1] - 3) < 0.05);
  });

  test("y: touching down never dips under the ground or the raw floor", () => {
    // a jump: rising, apex, falling, landing at 0, then standing
    const ys = [0, 0.3, 0.55, 0.7, 0.75, 0.7, 0.55, 0.3, 0, 0, 0, 0, 0];
    const poses = ys.map((y) => ({ x: 0, y, z: 0, yaw: 0 }));
    const out = drive(poses, "y");
    for (let i = 0; i < out.length; i++) assert.ok(out[i] >= -1e-9, `frame ${i}: y ${out[i]}`);
    // never under the raw floor of the step in play
    const r = rec({ ...prev, y: 0.2 }, { ...cur, y: 0 }, 1);
    for (const a of [0, 0.3, 0.7, 1]) { r.setAlpha(a); assert.ok(r.display("y") >= -1e-9); }
  });

  test("yaw takes the short way across the seam", () => {
    const poses = Array.from({ length: 20 }, (_, i) => ({ x: 0, y: 0, z: 0, yaw: wrap(3.0 + i * 0.1) }));
    const ys = drive(poses, "yaw");
    for (let i = 1; i < ys.length; i++) assert.ok(Math.abs(wrap(ys[i] - ys[i - 1])) < 0.1, `yaw jump ${ys[i - 1]} -> ${ys[i]}`);
  });

  test("keeps the decaying correction and snaps across a teleport", () => {
    assert.ok(Math.abs(rec(prev, cur, 0.5, { x: 0.3, y: 0, z: 0 }).display("x") - 10.6) < 1e-9);
    const r = rec(prev, cur, 0.5);
    r.display("x");
    r.setAlpha(0.5); put(r, { ...cur, x: 50 }, { ...cur, x: 50.2 });
    assert.ok(Math.abs(r.display("x") - 50.3) < 1e-9, "teleport snaps");
  });
});

function wrap(a) { return Math.atan2(Math.sin(a), Math.cos(a)); }

describe("roof-local drawing", () => {
  const L = { x: 0, y: 0, z: 0, yaw: 0, mode: 1, veh: 3 };
  const prev = { ...L, lx: 1, ly: 0.5, lz: -1, lyaw: 3.0 };
  const cur = { ...L, lx: 1.2, ly: 0.7, lz: -0.6, lyaw: -3.0 };

  test("lx, lz, ly and lyaw (wrapped) target cur + (cur - prev) * alpha", () => {
    assert.ok(Math.abs(rec(prev, cur, 0.5).display("lx") - 1.3) < 1e-9);
    assert.ok(Math.abs(rec(prev, cur, 0.5).display("lz") - -0.4) < 1e-9);
    assert.equal(rec(prev, cur, 0).display("lx"), cur.lx);
    // 3.0 -> -3.0 is a short way across pi (delta 0.283), not a sweep through 0: lyaw stays near pi
    const y = rec(prev, cur, 0.5).display("lyaw");
    assert.ok(Math.abs(Math.abs(y) - Math.PI) < 0.3 && Math.abs(y - cur.lyaw) < 0.3, `lyaw ${y}`);
  });

  test("snaps to the raw value when mode or veh changes (mount, dismount, next car)", () => {
    for (const change of [{ mode: 0 }, { veh: 4 }]) {
      const r = rec(prev, cur, 0.5);
      r.display("lx");
      r.setAlpha(0.6); put(r, { ...prev, ...change, lx: 4.8 }, { ...cur, ...change, lx: 5 });
      assert.ok(Math.abs(r.display("lx") - 5.12) < 1e-9, `${JSON.stringify(change)}: ${r.display("lx")}`);
    }
  });
});

describe("PoseSmoother: smooth: false and the generic options", () => {
  const sm = (o = {}) => new PoseSmoother({ channels: ["x", "y", "z", "yaw"], angles: ["yaw"], ...o });
  const put2 = (s, prev, cur) => { s.prev = { x: 0, y: 0, z: 0, yaw: 0, ...prev }; s.cur = { x: 0, y: 0, z: 0, yaw: 0, ...cur }; };

  test("smooth: false draws the plain extrapolated target, and still carries the owed offset", () => {
    const s = sm({ smooth: false });
    put2(s, { x: 1 }, { x: 1.2 });
    s.off.x = 0.3;
    s.setAlpha(0.5);
    assert.ok(Math.abs(s.display("x", 0) - (1.3 + 0.3)) < 1e-9);
  });

  test("the follower trails a moving target, the floor channel is never undercut, other fields pass through", () => {
    const s = sm();
    put2(s, { y: 1 }, { y: 0 });
    s.setAlpha(1);
    s.display("y", 0); // the first draw is the target itself
    s.setAlpha(1);
    assert.ok(s.display("y", 0) >= -1e-9, "never under min(prev.y, cur.y)");
    assert.equal(s.display("hp", 77), 77);
  });

  test("owe() eases small corrections and snaps teleport-sized ones", () => {
    const s = sm();
    assert.equal(s.owe([0.5, 0, 0]), 0.5);
    assert.equal(s.off.x, 0.5);
    s.owe([10, 0, 0]);
    assert.equal(s.off.x, 0);
  });
});

describe("one render time per frame", () => {
  test("Predict.value samples every field of a frame at the frame's instant", () => {
    const times = [];
    const net = { afterState: [], onReconnect() {}, sampleAt: (_e, _f, t) => (times.push(t), 1) };
    const p = new Predict(net);
    p.setFrameTime(1234.5);
    p.value({}, "x"); p.value({}, "z"); p.value({}, "yaw");
    assert.deepEqual(times, [1234.5, 1234.5, 1234.5]);
  });
});

describe("remote output smoothing", () => {
  function net(samples) {
    const n = Object.create(NetRoom.prototype);
    n.springs = new WeakMap();
    n.clock = { renderNow: () => 0 };
    n.raw = { sample: (_eid, _f, t) => samples(t), reckon: () => undefined };
    return n;
  }
  const ent = (kind) => ({ [EID]: 1, [KIND]: kind });

  test("damps patch micro-jitter on players / cars, passes other kinds through", () => {
    // 30 Hz patches: the sampled position wobbles +-2 cm around steady motion
    const wobble = (t) => 0.005 * t + (Math.floor(t / 33) % 2 ? 0.02 : -0.02);
    const run = (kind, smooth) => {
      const n = net(wobble), e = ent(kind), out = [];
      for (let t = 0; t < 600; t += 16.667) out.push(n.sampleAt(e, "x", t, smooth));
      const d = out.slice(1).map((v, i) => v - out[i]);
      return Math.sqrt(d.reduce((a, b) => a + (b - d.reduce((x, y) => x + y, 0) / d.length) ** 2, 0) / d.length);
    };
    const raw = run("players", false), players = run("players", true), cars = run("cars", true);
    assert.ok(players < raw * 0.8, `players ${players} vs raw ${raw}`);
    assert.ok(cars < raw * 0.85, `cars ${cars} vs raw ${raw}`);
    assert.equal(run("npcs", true), raw, "npcs are not smoothed");
  });

  test("snaps teleports, reads of one frame time agree, yaw takes the short way", () => {
    let x = 0;
    const n = net(() => x), e = ent("players");
    n.sampleAt(e, "x", 0, true);
    x = 100; // a respawn: no glide
    assert.equal(n.sampleAt(e, "x", 16.7, true), 100);
    x = 100.5;
    const a = n.sampleAt(e, "x", 33.4, true);
    assert.equal(n.sampleAt(e, "x", 33.4, true), a, "same frame time, same value");
    assert.ok(a > 100 && a < 100.5);
    let yaw = Math.PI - 0.01;
    const m = net(() => yaw), f = ent("cars");
    m.sampleAt(f, "yaw", 0, true);
    yaw = -Math.PI + 0.01; // across the seam
    const v = m.sampleAt(f, "yaw", 16.7, true);
    assert.ok(Math.abs(Math.abs(v) - Math.PI) < 0.02, `yaw ${v} went the long way`);
  });
});
