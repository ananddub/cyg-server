// Aiming, the crosshair ray, aim assist and local weapon effects.
import { sid } from "../net/wire.ts";
import { Vector3 } from "@pixi/3d";
import { CAR_TYPES, Mode, NpcState, PLAYER_RADIUS, Weapon, WEAPONS } from "../shared/constants.js";
import { BIN_R, binOnRay, CITY, rayCylinder, rayPrism, rayStatic, segmentClear } from "../shared/map.js";
import { AIM_Q, autoPitch, gullTarget, newPellet, pelletDamage, pelletDir, RACCOON_TOP, shotHeight, shotYaw, tracePellet, TOWNSFOLK_TOP, type ShotTarget } from "../shared/hitscan.js";
import { wrapAngle, type PlayerSim } from "../shared/kinematics.js";
import type { Game } from "./Game.js";
import { AIM_REACH, DamageNum } from "./gameTypes.js";
import { physPlayer } from "./players.js";

/**
 * Where our shots go: `aimYaw` and `aimPitch`, from where the server will shoot them from
 * over (mx, mz) (`shotHeight`), at whatever is under the crosshair.
 */
export function updateAim(gm: Game, mx: number, my: number, mz: number) {
  const c = gm.controls;
  const st = gm.me.state;
  gm.aimEye = gm.rig.mode === "behind";
  const oy = shotHeight(mx, my, mz, st.mode === Mode.Driving, gm.aimEye);
  gm.padLock = null;
  if (gm.aimEye) {
    // over the raccoon's back: the crosshair is the middle of the screen, and its ray (from
    // over us on: not at anything behind us) finds what you aim at; shots leave from that
    // line too, so they land right there. On a pad it helps onto whoever is close to it.
    const r = gm.rig.rayAt(gm.app.screen.width / 2, gm.app.screen.height / 2);
    const o = r.origin, d = r.direction;
    const from = Math.max(0, (mx - o.x) * d.x + (oy - o.y) * d.y + (mz - o.z) * d.z);
    const t = aimRay(gm, o, d, from, from + AIM_REACH);
    aimToward(gm, mx, oy, mz, o.x + d.x * t, o.y + d.y * t, o.z + d.z * t, gm.rig.lookYaw);
    if (c.device === "pad") {
      gm.aimYaw = aimAssist(gm, gm.aimYaw, mx, mz);
      const l = gm.padLock as { x: number; y: number; z: number } | null;
      if (l) aimToward(gm, mx, oy, mz, l.x, l.y + 0.9, l.z, gm.aimYaw);
    }
    return;
  }
  if (c.device === "pad") {
    // the right stick aims; let go of it and you aim where you're heading (in a car, ahead)
    const r = gm.rig.right, u = gm.rig.up;
    const toYaw = (v: { x: number; y: number }) => Math.atan2(r.x * v.x + u.x * v.y, r.z * v.x + u.z * v.y);
    let yaw: number | null = null;
    if (c.padAim) yaw = toYaw(c.padAim);
    else if (st.mode === Mode.Driving) yaw = st.yaw;
    else {
      const m = c.moveAxes();
      if (Math.hypot(m.x, m.y) > 0.3) yaw = toYaw(m);
    }
    if (yaw !== null) gm.aimYaw = aimAssist(gm, yaw, mx, mz);
    // a stick points across the ground only: up or down onto whoever it helped onto, else
    // the first one along it you can see, else level
    const l = gm.padLock as { x: number; y: number; z: number } | null;
    if (l) aimToward(gm, mx, oy, mz, l.x, l.y + 0.9, l.z, gm.aimYaw);
    else gm.aimPitch = autoAimPitch(gm, mx, oy, mz) ?? 0;
    return;
  }
  // overhead, the mouse: what's under the cursor, at its own height (someone on the street
  // below a roof, a roof across the street), or failing that the plane at gun height
  const r = gm.rig.rayAt(c.mouseX, c.mouseY);
  const o = r.origin, d = r.direction;
  const t = aimRay(gm, o, d, 0, AIM_REACH);
  const onTarget = gm.aimOnTarget;
  const hit = t < AIM_REACH ? gm.pickPoint.set(o.x + d.x * t, o.y + d.y * t, o.z + d.z * t) : gm.rig.pick(c.mouseX, c.mouseY, oy, gm.pickPoint);
  if (!hit) return;
  const dx = hit.x - mx, dz = hit.z - mz;
  if (dx * dx + dz * dz > 0.04) gm.aimYaw = Math.atan2(dx, dz);
  // from up here, up and down are hard to point at, and what the gun can see from where we
  // stand is hard to tell: at whoever is under the cursor if the gun can see them, else the
  // first one along the aim it can see, else at the cursor when it's on another level than
  // ours and in sight (down to the street from a roof's edge), else level (over the street,
  // not into it, nor into the roof we stand on)
  const sees = (onTarget || Math.abs(hit.y - my) > 0.75) && gunSees(gm, mx, oy, mz, hit);
  const auto = onTarget && sees ? null : autoAimPitch(gm, mx, oy, mz);
  if (auto !== null) gm.aimPitch = auto;
  else if (sees) aimToward(gm, mx, oy, mz, hit.x, hit.y, hit.z, gm.aimYaw);
  else gm.aimPitch = 0;
}

/** Is there a clear line from the gun at (ox, oy, oz) to the point `p` on a surface? */
export function gunSees(gm: Game, ox: number, oy: number, oz: number, p: Vector3): boolean {
  // (up to just short of it: the point itself is on the wall or the street it's in)
  const dx = p.x - ox, dy = p.y - oy, dz = p.z - oz, l = Math.hypot(dx, dy, dz);
  if (l < 0.2) return true;
  const k = 1 - 0.1 / l;
  return segmentClear(ox, oy, oz, ox + dx * k, oy + dy * k, oz + dz * k);
}

/** Aim from the muzzle (ox, oy, oz) at the point (px, py, pz); straight over or under it, along `yaw`. */
export function aimToward(gm: Game, ox: number, oy: number, oz: number, px: number, py: number, pz: number, yaw: number) {
  const dx = px - ox, dz = pz - oz, flat = Math.hypot(dx, dz);
  gm.aimYaw = flat > 0.2 ? Math.atan2(dx, dz) : yaw;
  gm.aimPitch = Math.atan2(py - oy, flat);
  gm.aimDist = Math.hypot(flat, py - oy);
}

/**
 * How far along the ray from `o` (unit `d`), from `from` up to `maxT`, the first thing in it
 * is: a raccoon, a townsperson, a car or a trash can as drawn, or the town as shots see it
 * (`rayStatic`). `maxT`: nothing (the sky). Never us, nor the car we drive.
 */
export function aimRay(gm: Game, o: Vector3, d: Vector3, from: number, maxT: number): number {
  const ox = o.x + d.x * from, oy = o.y + d.y * from, oz = o.z + d.z * from;
  const dx = d.x, dy = d.y, dz = d.z;
  let best = rayStatic(ox, oy, oz, dx, dy, dz, maxT - from);
  let onTarget = false;
  const take = (t: number) => { if (t >= 0 && t < best) { best = t; onTarget = true; } };
  for (const [sid, pe] of gm.players) {
    const dr = pe.drawn;
    if (!pe.active || !dr || sid === gm.room.sessionId || dr.pose === "hidden" || pe.p.mode === Mode.Dead) continue;
    if (pe.gull?.root.visible) { const q = gullTarget(dr.x, dr.y, dr.z); take(rayCylinder(ox, oy, oz, dx, dy, dz, best, q.x, q.z, q.r, q.y0, q.y1)); continue; }
    take(rayCylinder(ox, oy, oz, dx, dy, dz, best, dr.x, dr.z, PLAYER_RADIUS + 0.2, dr.y, dr.y + RACCOON_TOP));
  }
  for (const ne of gm.npcs.values()) {
    if (!ne.active || ne.npc.state > NpcState.Flying) continue;
    take(rayCylinder(ox, oy, oz, dx, dy, dz, best, ne.drawn.x, ne.drawn.z, 0.5, ne.drawn.y, ne.drawn.y + TOWNSFOLK_TOP));
  }
  const st = gm.me.state, b = gm.aimObb;
  for (const e of gm.cars.values()) {
    if (!e.active || e.car.state === 2 || (st.mode === Mode.Driving && e.car.id === st.veh)) continue;
    const type = CAR_TYPES[e.car.kind], p = e.pose;
    b.cx = p.x; b.cz = p.z; b.hx = type.halfW; b.hz = type.halfL; b.c = Math.cos(p.yaw); b.s = Math.sin(p.yaw);
    take(rayPrism(ox, oy, oz, dx, dy, dz, best, b, p.y, p.y + type.roof));
  }
  const bin = binOnRay(ox, oy, oz, dx, dy, dz, best);
  if (bin.i >= 0) { best = bin.t; onTarget = true; }
  gm.aimOnTarget = onTarget;
  return from + best;
}

/** `autoPitch` along our aim, against everyone as drawn (null: nobody to pitch onto, or no gun out). */
export function autoAimPitch(gm: Game, mx: number, oy: number, mz: number): number | null {
  const st = gm.me.state;
  if (st.weapon === Weapon.Fists || st.weapon === Weapon.Grenade) return null;
  const ts = drawnTargets(gm, gm.room.sessionId, st.mode === Mode.Driving ? st.veh : -1);
  return autoPitch(mx, oy, mz, gm.aimYaw, WEAPONS[st.weapon].range, ts);
}

/**
 * Everyone and everything a shot can hit, as drawn (shared: read it before the next call),
 * but the shooter `skipSid` and the car they drive (`skipCar`). Us included, when it's
 * someone else's shot.
 */
export function drawnTargets(gm: Game, skipSid: string, skipCar: number): ShotTarget[] {
  const ts = gm.aimTargets;
  ts.length = 0;
  for (const [sid, pe] of gm.players) {
    const dr = pe.drawn;
    if (!pe.active || !dr || sid === skipSid || dr.pose === "hidden" || pe.p.mode === Mode.Dead) continue;
    ts.push(pe.gull?.root.visible ? gullTarget(dr.x, dr.y, dr.z) : { x: dr.x, z: dr.z, y0: dr.y, y1: dr.y + RACCOON_TOP, y: dr.y + 0.9, r: PLAYER_RADIUS + 0.2 });
  }
  for (const ne of gm.npcs.values()) {
    if (!ne.active || ne.npc.state > NpcState.Flying) continue;
    ts.push({ x: ne.drawn.x, z: ne.drawn.z, y0: ne.drawn.y, y1: ne.drawn.y + TOWNSFOLK_TOP, y: ne.drawn.y + 0.8, r: 0.5 });
  }
  for (const e of gm.cars.values()) {
    if (!e.active || e.car.state === 2 || e.car.id === skipCar) continue;
    const type = CAR_TYPES[e.car.kind], p = e.pose;
    ts.push({ x: p.x, z: p.z, y0: p.y, y1: p.y + type.roof, y: p.y + type.roof * 0.55, r: 0, yaw: p.yaw, hw: type.halfW, hl: type.halfL });
  }
  return ts;
}

/**
 * A stick can't point as finely as a mouse: on a pad, an aim close to a raccoon or a
 * townsperson in range turns onto them. The cone narrows with distance (about 2 m either
 * side, 3.5°..12°). Not for a stink bomb, whose arc shows exactly where it'll land, and never
 * onto anyone in a trash can (or a car), or off screen: only those you can see standing.
 */
export function aimAssist(gm: Game, yaw: number, mx: number, mz: number): number {
  const st = gm.me.state;
  if (st.weapon === Weapon.Grenade || st.charge > 0) return yaw;
  const range = st.weapon === Weapon.Fists && st.mode !== Mode.Driving ? 2.6 : WEAPONS[st.weapon].range;
  let best = 1, bestYaw = yaw;
  let lock: { x: number; y: number; z: number } | null = null;
  const consider = (x: number, y: number, z: number, weight: number) => {
    const dx = x - mx, dz = z - mz, d = Math.hypot(dx, dz);
    if (d < 0.4 || d > range) return;
    const to = Math.atan2(dx, dz);
    const cone = Math.min(0.21, Math.max(0.06, Math.atan2(2, d)));
    const score = (Math.abs(wrapAngle(to - yaw)) / cone) * weight;
    if (score >= best) return;
    // only someone on screen (a mouse can't point past its edge either)
    const at = gm.view3d.worldToScreen(gm.assistTmp.set(x, y + 0.9, z), gm.assistAt);
    if (!at || at.x < 0 || at.y < 0 || at.x > gm.app.screen.width || at.y > gm.app.screen.height) return;
    best = score; bestYaw = to; lock = { x, y, z };
  };
  for (const [sid, pe] of gm.players) {
    const dr = pe.drawn;
    // (raccoons, not gulls: their own view isn't the raccoon's)
    if (!pe.active || sid === gm.room.sessionId || !dr || !pe.view.root.visible || (dr.pose !== "move" && dr.pose !== "air")) continue;
    // raccoons first
    consider(dr.x, dr.y, dr.z, 0.8);
  }
  for (const ne of gm.npcs.values()) {
    if (!ne.active || ne.npc.state > NpcState.Flee || !ne.view.root.visible) continue;
    consider(ne.drawn.x, ne.drawn.y, ne.drawn.z, 1);
  }
  gm.padLock = lock;
  return bestYaw;
}

/**
 * Client-side verdict for our shot, against the world as the server will rewind it (the same
 * `tracePellet` the server runs). `ends` holds each pellet's end as x, y, z, and `landed`
 * whether it hit anything (or just ran out of range). `hit.nums`: what each raccoon hit takes
 * (summed the way the server sums it), and where over it to say so.
 */
export function localShot(gm: Game, s: PlayerSim, aim: number, pitch: number, eye: boolean, tick: number, reckonTime: number) {
  const w = WEAPONS[s.weapon];
  const ox = s.x, oz = s.z, oy = shotHeight(s.x, s.y, s.z, s.mode === Mode.Driving, eye);
  const ends: number[] = [];
  /** Trash cans the pellets hit (each once). */
  const bins: number[] = [];
  let hit: { x: number; y: number; z: number } | null = null;
  const targets: ShotTarget[] = [];
  /** The raccoons' session ids (they come first among the targets). */
  const keys: string[] = [];
  const npcPos = { x: 0, y: 0, z: 0 };
  const gulls: { x: number; y: number; z: number }[] = [];
  for (const [sid, pe] of gm.players) {
    if (!pe.active || sid === gm.room.sessionId || pe.p.mode === Mode.Dead) continue;
    const st = physPlayer(gm, pe, reckonTime);
    if (!st) continue;
    if ((pe.tl.at(gm.remoteTime) ?? pe.p).mode === Mode.Gull) { gulls.push(st); continue; }
    targets.push({ x: st.x, z: st.z, y0: st.y, y1: st.y + RACCOON_TOP, y: st.y + 0.9, r: PLAYER_RADIUS + 0.2 }); keys.push(sid);
  }
  const raccoons = keys.length;
  for (const q of gulls) targets.push(gullTarget(q.x, q.y, q.z));
  for (const ne of gm.npcs.values()) {
    if (!ne.active || ne.npc.state > NpcState.Flying) continue;
    const n = gm.predict.readAt(ne.npc, ["x", "y", "z"], reckonTime, npcPos);
    targets.push({ x: n.x, z: n.z, y0: n.y, y1: n.y + TOWNSFOLK_TOP, y: n.y + 0.8, r: 0.5 });
  }
  for (const ce of gm.cars.values()) {
    if (!ce.active || ce.car.state === 2 || (s.mode === Mode.Driving && ce.car.id === s.veh)) continue;
    const t0 = CAR_TYPES[ce.car.kind];
    const c = ce.car;
    targets.push({
      x: gm.phys.value(c, "x"), z: gm.phys.value(c, "z"), y0: c.y, y1: c.y + t0.roof, y: c.y + t0.roof * 0.55, r: 0,
      yaw: gm.phys.value(c, "yaw"), hw: t0.halfW, hl: t0.halfL,
    });
  }
  const pel = newPellet(), dir = { yaw: 0, pitch: 0 };
  const landed: boolean[] = [], dmg = new Array<number>(raccoons).fill(0);
  // (the yaw rounded as the server rounds it for everyone watching)
  const yaw = Math.round(shotYaw(aim, s.weapon, tick) * AIM_Q) / AIM_Q;
  for (let k = 0; k < w.pellets; k++) {
    pelletDir(yaw, pitch, s.weapon, k, dir);
    tracePellet(ox, oy, oz, dir.yaw, dir.pitch, w.range, targets, pel);
    if (pel.bin >= 0 && !bins.includes(pel.bin)) bins.push(pel.bin);
    ends.push(pel.x, pel.y, pel.z);
    landed.push(pel.target >= 0 || pel.bin >= 0 || pel.t < w.range - 1e-3);
    if (pel.target >= 0 && !hit) hit = { x: pel.x, y: pel.y, z: pel.z };
    if (pel.target >= 0 && pel.target < raccoons) dmg[pel.target] += pelletDamage(s.weapon, pel.t);
  }
  const nums: DamageNum[] = [];
  for (let i = 0; i < raccoons; i++) {
    if (dmg[i] > 0) nums.push({ k: keys[i], d: Math.round(dmg[i]), x: targets[i].x, y: targets[i].y1 + 0.35, z: targets[i].z });
  }
  return { ends, landed, hit: hit ? { ...hit, nums } : null, bins };
}

/**
 * One pellet's look, from the gun as drawn at `from` to where it ended: its streak (thinning out
 * over its last stretch if it hit nothing), the bits where it landed, and the Blunderbuss's junk
 * flying out along it. All drawn from what gm client already knows: none of it is sent.
 */
export function pelletFx(gm: Game, from: { x: number; y: number; z: number }, x: number, y: number, z: number, weapon: number, landed: boolean) {
  gm.fx.tracer(from.x, from.y, from.z, x, y, z, weapon, !landed);
  if (landed) gm.fx.impact(x, y, z, 4, weapon);
  if (weapon === Weapon.Shotgun) gm.fx.junk(from.x, from.y, from.z, x, y, z);
}

/** Our hits' damage numbers, over the raccoons they hit (`sign` -1: take them back). */
export function damageNumbers(gm: Game, nums: DamageNum[] | undefined, sign: number) {
  for (const n of nums ?? []) {
    const at = gm.view3d.worldToScreen(gm.tmp.set(n.x, n.y, n.z), gm.screen);
    if (at) gm.hud.damageNumber(n.k, n.d * sign, at.x, at.y);
  }
}

/** Trash cans a slap at `aim` reaches (as the server judges it in `Combat.melee`). */
export function binsInReach(gm: Game, s: PlayerSim, aim: number): number[] {
  const dx = Math.sin(aim), dz = Math.cos(aim);
  const out: number[] = [];
  CITY.bins.forEach((b, i) => {
    const rx = b.x - s.x, rz = b.z - s.z;
    const along = rx * dx + rz * dz;
    if (Math.abs(b.y - s.y) < 1.2 && along > -0.2 && along - BIN_R < WEAPONS[0].range && Math.abs(rx * dz - rz * dx) < 0.9 + BIN_R * 0.5) out.push(i);
  });
  return out;
}

export function localPunch(gm: Game, s: PlayerSim, aim: number, reckonTime: number) {
  const dx = Math.sin(aim), dz = Math.cos(aim);
  const reach = (x: number, z: number) => {
    const rx = x - s.x, rz = z - s.z;
    const along = rx * dx + rz * dz;
    return along > -0.2 && along < WEAPONS[0].range && Math.abs(rx * dz - rz * dx) < 0.9;
  };
  for (const [sid, pe] of gm.players) {
    if (!pe.active || sid === gm.room.sessionId || pe.p.mode === Mode.Dead) continue;
    const st = physPlayer(gm, pe, reckonTime);
    if (st && reach(st.x, st.z) && Math.abs(st.y - s.y) <= 1.2) {
      return { x: st.x, y: st.y + 0.9, z: st.z, nums: [{ k: sid, d: WEAPONS[Weapon.Fists].damage, x: st.x, y: st.y + RACCOON_TOP + 0.35, z: st.z }] };
    }
  }
  const npcPos = { x: 0, y: 0, z: 0 };
  for (const ne of gm.npcs.values()) {
    if (!ne.active || ne.npc.state > NpcState.Flee) continue;
    const { x, y, z } = gm.predict.readAt(ne.npc, ["x", "y", "z"], reckonTime, npcPos);
    if (reach(x, z) && Math.abs(y - s.y) <= 1.2) return { x, y: y + 0.9, z };
  }
  return null;
}
