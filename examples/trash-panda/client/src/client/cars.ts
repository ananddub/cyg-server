// Cars: pose per frame, drawing, skid marks.
import { CAR_GARBAGE, CAR_TYPES, CarLight, Mode } from "../shared/constants.js";
import { groundHeight } from "../shared/map.js";
import { carLights, wrapAngle, type PlayerSim } from "../shared/kinematics.js";
import { sfx } from "./Sfx.js";
import { WHEEL_TRACK } from "./views/CarView.js";
import { humanLook, raccoonLook } from "./views/looks.js";
import type { Game } from "./Game.js";
import { CarEntry } from "./gameTypes.js";

/** The channels of a car's drawn pose, read in one `Predict.pose` call, and its reused result. */
const CAR_POSE = ["x", "y", "z", "yaw", "vx", "vz"] as const;
const carRead = { x: 0, y: 0, z: 0, yaw: 0, vx: 0, vz: 0 };

/** Render pose of a car: our prediction when we drive it, the interpolated stream otherwise. */
export function updateCarPose(gm: Game, e: CarEntry, dt: number) {
  const st = gm.me.state;
  // decided by the prediction alone: the server's `driver` field is a round trip late
  const mine = st.mode === Mode.Driving && st.veh === e.car.id;
  let x: number, y: number, z: number, yaw: number, vx: number, vz: number;
  if (mine) {
    const raw = gm.rawSelf;
    const p = raw ? st : gm.predict.pose(gm.self, CAR_POSE, carRead);
    x = p.x; y = p.y; z = p.z; yaw = p.yaw; vx = p.vx; vz = p.vz;
  } else {
    const c = e.car;
    const p = gm.predict.pose(c, CAR_POSE, carRead);
    x = p.x; y = p.y; z = p.z; yaw = p.yaw; vx = p.vx; vz = p.vz;
    if (e.mine) {
      // just stepped out: the stream still trails our prediction by its whole lag
      // (interp delay + round trip + input queueing). Measure it along the motion.
      const v2 = vx * vx + vz * vz;
      const lag = v2 > 1 ? ((e.pose.x - x) * vx + (e.pose.z - z) * vz) / v2 : 0;
      e.leadS = Math.max(0, Math.min(0.5, lag));
      e.leading = e.leadS > 0;
      e.lead = 1;
      e.lvx = e.pose.vx; e.lvz = e.pose.vz;
    }
    // the car we just left keeps rolling from where we left it: project the lag away
    // until someone else takes it or it stops (the server coasts it with the same physics)
    const sp = Math.hypot(vx, vz);
    if (e.leading && ((c.driver !== "" && c.driver !== gm.room.sessionId) || c.state !== 0 || sp < 0.05)) e.leading = false;
    e.lead += ((e.leading ? 1 : 0) - e.lead) * (1 - Math.exp(-dt / 0.15));
    if (e.lead > 0.001) {
      const f = 1 - Math.exp(-dt / 0.2);
      e.lvx += (vx - e.lvx) * f; e.lvz += (vz - e.lvz) * f;
      const k = e.lead * e.leadS * Math.min(1, sp / 2);
      x += e.lvx * k; z += e.lvz * k;
    }
  }
  if (mine !== e.mine) {
    // switching render source: glide from where the car was drawn
    e.ox = e.pose.x - x; e.oz = e.pose.z - z; e.oyaw = wrapAngle(e.pose.yaw - yaw);
    if (Math.hypot(e.ox, e.oz) > 15) { e.ox = 0; e.oz = 0; e.oyaw = 0; }
    e.mine = mine;
  }
  const k = Math.exp(-dt / 0.12);
  e.ox *= k; e.oz *= k; e.oyaw *= k;
  e.pose.x = x + e.ox; e.pose.y = y; e.pose.z = z + e.oz; e.pose.yaw = yaw + e.oyaw;
  e.pose.vx = vx; e.pose.vz = vz;
  // its acceleration, smoothed (per-patch velocities are jittery)
  const lp = 1 - Math.exp(-dt / 0.12);
  e.ax += ((vx - e.pvx) / Math.max(dt, 1e-3) - e.ax) * lp;
  e.az += ((vz - e.pvz) / Math.max(dt, 1e-3) - e.az) * lp;
  e.pvx = vx; e.pvz = vz;
}

export function renderCars(gm: Game, dt: number) {
  let screech = 0;
  for (const e of gm.cars.values()) {
    if (!e.active) continue;
    e.view.root.visible = true;
    const c = e.car;
    // who sits at the wheel: us (predicted), or whoever the stream says at the drawn time
    const driver = e.mine ? gm.room.sessionId : c.state === 2 ? "" : (e.driver.at(gm.remoteTime) ?? c.driver);
    if (c.state === 2 || !driver) e.view.setDriver("", null);
    else if (driver === "npc") e.view.setDriver(`npc${c.id}`, humanLook(c.id * 7919, c.kind === 2 ? "pest" : c.kind === CAR_GARBAGE ? "binman" : undefined));
    else {
      const pe = gm.players.get(driver);
      e.view.setDriver(driver, pe ? raccoonLook(pe.p.look) : null);
    }

    // the car we drive: its lights from our own feet (the stream's are a round trip late)
    const lights = e.mine ? carLights(gm.me.state as PlayerSim, gm.input.data) : c.lights;
    e.view.update(dt, {
      x: e.pose.x, y: e.pose.y, z: e.pose.z, yaw: e.pose.yaw, vx: e.pose.vx, vz: e.pose.vz,
      steer: e.mine ? gm.predict.value(gm.self, "steer") : gm.predict.value(c, "steer"),
      state: c.state, hp: c.hp, siren: c.siren,
      lights,
      yawRate: e.mine ? gm.predict.value(gm.self, "yawRate") : undefined,
      kinematic: !e.mine && c.driver === "npc",
    });
    // its engine, if a raccoon drives it (AI traffic keeps quiet). The gas: ours from the
    // pedals, as the step reads them; someone else's from how their car picks up speed (it
    // coasts down at 3.5 m/s², and flat out near top speed still gains about 1)
    if (c.state !== 2 && driver && (driver !== "npc" || c.kind === CAR_GARBAGE)) {
      const vF = e.pose.vx * Math.sin(e.pose.yaw) + e.pose.vz * Math.cos(e.pose.yaw);
      const braking = !!(lights & CarLight.Brake), handbrake = !!(lights & CarLight.Handbrake);
      const drive = e.mine ? (braking ? 0 : gm.input.data.throttle / 100)
        : lights & CarLight.Reverse ? -1
        : braking ? 0 : Math.max(0, Math.min(1, (e.view.accF + 1.5 * Math.min(1, Math.abs(vF) / 5)) / 3));
      sfx.engine(c.id, c.kind, e.mine, {
        vF, drive, brake: braking ? 1 : 0, handbrake, spin: handbrake ? 0 : e.view.skid[0], air: e.pose.y > 0.05,
      }, e.pose.x, e.pose.z);
    }
    const near = (e.pose.x - gm.rig.focus.x) ** 2 + (e.pose.z - gm.rig.focus.z) ** 2 < 90 * 90;
    if (!near) continue;
    if (e.view.thud > 3) {
      // a hard landing kicks up dust off both ends
      const fx = Math.sin(e.pose.yaw) * e.view.halfL * 0.6, fz = Math.cos(e.pose.yaw) * e.view.halfL * 0.6, n = Math.round(e.view.thud);
      gm.fx.dustPuff(e.pose.x + fx, e.pose.y, e.pose.z + fz, n);
      gm.fx.dustPuff(e.pose.x - fx, e.pose.y, e.pose.z - fz, n);
    }
    if (c.state === 1) gm.fx.burn(e.pose.x, e.pose.y + 1.2, e.pose.z, dt);
    else if (c.state === 2) gm.fx.smokeTrail(e.pose.x, e.pose.y + 1, e.pose.z, dt, 6, 0x3a3b40);
    else if (c.hp < 45) {
      const fx = Math.sin(e.pose.yaw), fz = Math.cos(e.pose.yaw);
      gm.fx.smokeTrail(e.pose.x + fx * e.view.halfL * 0.7, e.pose.y + 1.1, e.pose.z + fz * e.view.halfL * 0.7, dt, c.hp < 25 ? 18 : 7, c.hp < 25 ? 0x55575e : 0xb0b3ba);
    }
    screech = Math.max(screech, skid(gm, e, dt));
  }
  sfx.setSkid(screech);
  sfx.endEngines(dt);
}

/**
 * A car's skidding wheels: marks on the road, smoke off the rear tyres. Returns how loud its
 * tyres screech where we listen (0..1).
 */
export function skid(gm: Game, e: CarEntry, dt: number): number {
  const sk = e.view.skid, type = CAR_TYPES[e.car.kind];
  const fx = Math.sin(e.pose.yaw), fz = Math.cos(e.pose.yaw), lx = Math.cos(e.pose.yaw), lz = -Math.sin(e.pose.yaw);
  const track = type.halfW * WHEEL_TRACK;
  let loud = 0;
  for (let w = 0; w < 4; w++) {
    const key = `${e.car.id}:${w}`;
    const heat = sk[w];
    if (heat < 0.04) { gm.skidMarks.lift(key); continue; }
    const along = w < 2 ? -type.axle : type.axle, side = w % 2 ? -track : track;
    const x = e.pose.x + fx * along + lx * side, z = e.pose.z + fz * along + lz * side;
    gm.skidMarks.lay(key, x, groundHeight(x, z, e.pose.y + 0.3), z, heat);
    if (w < 2 && heat > 0.3 && Math.random() < heat * dt * 28) gm.fx.driftSmoke(x, z);
    loud = Math.max(loud, heat);
  }
  return loud * sfx.att(e.pose.x, e.pose.z, 60);
}
