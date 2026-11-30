// The Rust step in WASM (`trash_panda_predict.wasm`) driven by hand: parity of its fields with the
// shapes the game reads, and `stepEvents` recovering the old step's event bits from the 27 fields.
//
//   cargo build -p trash-panda-predict --target wasm32-unknown-unknown --release
//   node --import ./test/ts-register.mjs --test --test-force-exit test/step_events.test.mjs
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { before, describe, test } from "node:test";

import { compilePredict, EMPTY_WORLD, encodeWorld, PREDICT_FIELDS, PREDICT_GAME_FIELDS, RaccoonStepper } from "../src/net/PredictWasm.ts";
import { stepEvents } from "../src/net/stepEvents.ts";
import { EV_FIRE, EV_JUMP, EV_LAND, EV_PUNCH } from "../src/shared/kinematics.js";
import { newPlayerInput } from "../src/shared/schema.js";
import { exampleDir, predictWasm, root } from "./harness.mjs";

/** `Cmd::Frame` bytes, as `#[derive(CygInput)]` writes them: tag, mx mz throttle steer (i8), aim f32, pitch i16, buttons, weapon. */
function frame(d) {
  const b = new Uint8Array(13);
  const v = new DataView(b.buffer);
  v.setInt8(1, d.mx ?? 0); v.setInt8(2, d.mz ?? 0); v.setInt8(3, d.throttle ?? 0); v.setInt8(4, d.steer ?? 0);
  v.setFloat32(5, d.aim ?? 0, true); v.setInt16(9, d.pitch ?? 0, true);
  v.setUint8(11, (d.fire ? 1 : 0) | (d.jump ? 2 : 0) | (d.sprint ? 4 : 0) | (d.use ? 8 : 0) | (d.nade ? 16 : 0));
  v.setUint8(12, d.weapon ?? 0);
  return b;
}

let stepper;
before(async () => {
  void exampleDir;
  execFileSync("cargo", ["build", "-p", "trash-panda-predict", "--target", "wasm32-unknown-unknown", "--release"], { cwd: root, stdio: "inherit" });
  stepper = await RaccoonStepper.create(await compilePredict(predictWasm()));
});

const raccoon = (over = {}) => {
  const p = Object.fromEntries(PREDICT_GAME_FIELDS.map((k) => [k, 0]));
  Object.assign(p, { x: -47.5, z: -48.3, mode: 0, grounded: true, weapon: 0, ...over });
  return p;
};
const run = (p, d, world = EMPTY_WORLD) => {
  const vals = new Float32Array(PREDICT_GAME_FIELDS.map((k) => (p[k] === true ? 1 : p[k] === false ? 0 : p[k])));
  stepper.step(vals, frame(d), encodeWorld({ ...world, server_time: 1000 }));
  const out = { ...p };
  PREDICT_GAME_FIELDS.forEach((k, i) => { out[k] = k === "grounded" ? vals[i] !== 0 : vals[i]; });
  return out;
};

describe("the predict wasm", () => {
  test("exports the 27 fields in the order the reconciler maps them", () => {
    assert.deepEqual(stepper.fields(), [...PREDICT_FIELDS]);
    assert.equal(PREDICT_GAME_FIELDS.length, 27);
  });

  test("a step is deterministic: the same fields, input and world give the same bits", () => {
    const a = run(raccoon(), { mx: 100, aim: 1 });
    const b = run(raccoon(), { mx: 100, aim: 1 });
    assert.deepEqual(a, b);
    assert.ok(a.x > -47.5 + 0.05, "she ran");
  });

  test("the world is read: a wall in front stops her, one behind doesn't", () => {
    const wall = (x) => ({ id: 9, kind: 0, flags: 2, x, z: -48.3, yaw: Math.PI / 2, vx: 0, vz: 0, half_w: 3, half_l: 0.5, roof: 5 });
    let free = raccoon(), blocked = raccoon(), behind = raccoon();
    for (let i = 0; i < 14; i++) {
      free = run(free, { mx: 100, aim: Math.PI / 2 });
      blocked = run(blocked, { mx: 100, aim: Math.PI / 2 }, { ...EMPTY_WORLD, cars: [wall(-46.5)] });
      behind = run(behind, { mx: 100, aim: Math.PI / 2 }, { ...EMPTY_WORLD, cars: [wall(-50.5)] });
    }
    assert.ok(free.x - -47.5 > 2, `free ${free.x}`);
    assert.ok(blocked.x < -46.5 - 0.5, `blocked at ${blocked.x}`);
    assert.ok(Math.abs(behind.x - free.x) < 1e-3, "a wall behind doesn't matter");
  });

  test("loot in the world is grabbed (and named): a can of ammo adds ammo and stepEvents names it", () => {
    const pk = { id: 41, kind: 1, flags: 0, x: -47.5, y: 0, z: -48.3 };
    const before = raccoon();
    const after = run(before, {}, { ...EMPTY_WORLD, pickups: [pk] });
    assert.ok(after.ammo1 > before.ammo1, `ammo ${before.ammo1} -> ${after.ammo1}`);
    const e = stepEvents(before, after, newPlayerInput(), [pk]);
    assert.equal(e.picked, 41);
  });
});

describe("stepEvents reads the step's events off the fields", () => {
  test("a jump, then the landing", () => {
    let p = raccoon();
    p = run(p, {}); // settle
    const jump = run(p, { jump: true });
    assert.ok(stepEvents(p, jump, { ...newPlayerInput(), jump: true }).ev & EV_JUMP, "EV_JUMP");
    let q = jump, landed = 0;
    for (let i = 0; i < 90 && !landed; i++) { const n = run(q, {}); landed = stepEvents(q, n, newPlayerInput()).ev & EV_LAND; q = n; }
    assert.ok(landed, "EV_LAND");
  });

  test("a paw slap (fists) is EV_PUNCH, a pistol shot EV_FIRE and spends a round", () => {
    const p = run(raccoon(), {});
    const punch = run(p, { fire: true });
    assert.ok(stepEvents(p, punch, { ...newPlayerInput(), fire: true }).ev & EV_PUNCH);
    const armed = raccoon({ weapon: 1, ammo1: 10 });
    const shot = run(armed, { fire: true, weapon: 1 });
    assert.equal(shot.ammo1, 9);
    assert.ok(stepEvents(armed, shot, { ...newPlayerInput(), fire: true, weapon: 1 }).ev & EV_FIRE);
    const idle = run(armed, { weapon: 1 });
    assert.equal(stepEvents(armed, idle, { ...newPlayerInput(), weapon: 1 }).ev & (EV_FIRE | EV_PUNCH), 0, "no click, no shot");
  });
});
