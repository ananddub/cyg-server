/**
 * Client-side kinematics that are NOT the player step: the shapes the game reads the predicted
 * raccoon through, the event bits it reacts to, and the small deterministic helpers the views
 * share with the server (stink bombs, droppings, wheels, lamp-post falls, townsfolk flights).
 *
 * The player step itself lives in Rust (`examples/trash-panda/sim`) and runs in the browser as
 * `trash_panda_predict.wasm` through `room.predictWasm` (see `net/PredictWasm.ts`).
 */
import {
  CAR_COUNTER, CAR_COUNTER_FROM, CAR_STEER_FALL, CAR_STEER_MAX, CAR_STEER_MIN, CarLight, GRAVITY, GRENADE_CHARGE_STEPS, GRENADE_FUSE_MS,
  GRENADE_MAX_DIST, GRENADE_MIN_DIST, GRENADE_RADIUS, GRENADE_THROW_UP, GULL_SNATCH_DOWN, Mode, SEWER_AIR_MIN_S, SEWER_AIR_REFILL, SEWER_AIR_S,
  TICK_RATE, ticks, Weapon,
} from "./constants.js";
import { ceilingAbove, collideBody, groundHeight, type XZ } from "./map.js";
import type { CarPose } from "./train.js";

// ---------------------------------------------------------------- shapes
export interface PlayerSim {
  x: number; y: number; z: number;
  vx: number; vy: number; vz: number;
  yaw: number;
  mode: number;
  veh: number;
  lx: number; ly: number; lz: number;
  /** Facing relative to the platform while riding a roof (world `yaw` is kept in step). */
  lyaw: number;
  steer: number; yawRate: number;
  grounded: boolean;
  weapon: number;
  ammo1: number; ammo2: number; ammo3: number; ammo4: number;
  cd: number;
  timer: number;
  /** Steps of the zoomies left (a coffee): faster on foot, and facing where you run. */
  zoomies: number;
  /** Steps a stink bomb has been wound up (0: not winding up); see `stepWeapon`. */
  charge: number;
  /** Steps left in which a jump still works after walking off an edge (see `stepFoot`). */
  coyote: number;
  /**
   * Sewer air breathed: SEWER_AIR_REFILL a step down there, aired out one a step up top. At
   * `SEWER_AIR` the breath is used up (see `stepSewer`); a dive needs SEWER_AIR_MIN_S of it left.
   */
  stench: number;
}

export interface InputLike {
  mx: number; mz: number; throttle: number; steer: number; aim: number;
  fire: boolean; jump: boolean; sprint: boolean; use: boolean; weapon: number;
  /** G (or LT) held: winding up a stink bomb, whatever you hold. */
  nade?: boolean;
  /** How far up a shot flies (1/AIM_Q rad; see `PlayerInput.pitch`): a Blunderbuss blast kicks back along it. */
  pitch?: number;
}

/** A lamp post knocked over: which one (index into `CITY.poles`), and which way it falls (`poleFall`). */
export interface PoleKnock { i: number; fall: number }

/**
 * A townsperson a driven car ran over: who (their `npcs` key), where they were, and their launch.
 * `at`: when in the step the car reached them, as a fraction of it (0 < at <= 1). They take off
 * then: `at` of a step after the input's stamp (a car is drawn reaching them then, too).
 */
export interface RunOver { key: string; x: number; y: number; z: number; vx: number; vy: number; vz: number; at: number }

/** A townsperson a car can hit (walking, fleeing or lying KO), where the acting player saw them. */
export interface SeenNpc { key: string; x: number; y: number; z: number }

/** A car as the acting player saw it. */
export interface SeenCar extends CarPose {
  id: number;
  kind: number;
  /** Someone (player or AI) is at the wheel. */
  driven: boolean;
  /** A burnt-out wreck: solid, but nobody gets in or rides it. */
  wreck: boolean;
}

/**
 * The golden dumpster (see `GarbageDay`) is solid and you can stand on it: `WorldView.cars` lists it
 * with this id, as a wreck (nobody drives it or rides it), so the step needs nothing new for it.
 */
export const CRATE_ID = -2;

// ---------------------------------------------------------------- events
export const EV_JUMP = 1;

export const EV_LAND = 2;

export const EV_FIRE = 4;

export const EV_THROW = 8;

export const EV_ENTER = 16;

export const EV_EXIT = 32;

export const EV_TRAIN_HIT = 64;

/** Jumped into the side of a car or a train and climbed up onto its roof. */
export const EV_CLIMB = 128;

export const EV_CRASH = 256;

export const EV_ROOF_LAND = 512;

export const EV_FALL_OFF = 1024;

export const EV_PUNCH = 2048;

export const EV_PICKUP = 4096;

/** A train rider walked or jumped over a coupling onto the next car (`veh` changed). */
export const EV_COUPLE = 8192;

/** Dove into a trash can (`veh` = which one). */
export const EV_HIDE = 16384;

/** Hopped back out of one (on our own: E, Space or a shot). */
export const EV_UNHIDE = 32768;

/** Landed from a fall high enough to daze you (`Mode.Knocked` for FALL_DAZE). */
export const EV_DAZE = 65536;

/** Ran into a wall with the zoomies and stuck to it (`Mode.Wall`). */
export const EV_WALL = 131072;

/** Down a manhole, into the sewer (`ctx.hole`: which one): dove in, or fell into an open one. */
export const EV_SEWER = 1 << 18;

/** Climbed back out of the sewer (`ctx.hole`: where). */
export const EV_UNSEWER = 1 << 19;

/** Stopped under a manhole down in the sewer. */
export const EV_ARRIVE = 1 << 20;

/** A gull let go of a dropping (`ctx.poop`). */
export const EV_POOP = 1 << 21;

/** A gull snatched loot (`ctx.snatched`), or let go of what it carried (`ctx.dropped`). */
export const EV_SNATCH = 1 << 22;

export const EV_DROP = 1 << 23;

// ---------------------------------------------------------------- helpers
export const wrapAngle = (a: number) => {
  a = (a + Math.PI) % (Math.PI * 2);
  if (a < 0) a += Math.PI * 2;
  return a - Math.PI;
};

const clamp = (v: number, lo: number, hi: number) => (v < lo ? lo : v > hi ? hi : v);

/** Is a loot can at (x, y, z) within grabbing reach of `p`? */
export function inPickupReach(p: { x: number; y: number; z: number }, x: number, y: number, z: number) {
  return (p.x - x) ** 2 + (p.z - z) ** 2 <= 1.5 * 1.5 && Math.abs(p.y - y) <= 1.6;
}

export function getAmmo(p: PlayerSim, w: number): number {
  switch (w) {
    case Weapon.Pistol: return p.ammo1;
    case Weapon.Smg: return p.ammo2;
    case Weapon.Shotgun: return p.ammo3;
    case Weapon.Grenade: return p.ammo4;
    default: return Infinity;
  }
}

/** Local (platform frame) → world. Local +Z = platform forward, +X = its left. */
export function localToWorld(pl: { x: number; z: number; yaw: number }, lx: number, lz: number, out: XZ): XZ {
  const c = Math.cos(pl.yaw), s = Math.sin(pl.yaw);
  out.x = pl.x + lx * c + lz * s;
  out.z = pl.z - lx * s + lz * c;
  return out;
}

const _xz: XZ = { x: 0, z: 0 };

/** The `stench` at which a breath is used up. */
export const SEWER_AIR = ticks(SEWER_AIR_S) * SEWER_AIR_REFILL;

/** Seconds of breath left (SEWER_AIR_S: a full one). */
export const airLeft = (p: { stench: number }) => (SEWER_AIR - p.stench) / (SEWER_AIR_REFILL * TICK_RATE);

/** Breath enough for a dive. */
export const canDive = (p: { stench: number }) => p.stench <= SEWER_AIR - ticks(SEWER_AIR_MIN_S) * SEWER_AIR_REFILL;

/** Can loot at (x, y, z) be snatched by a gull at (gx, gy, gz)? (Under its feet, not above it.) */
export function inSnatchReach(gx: number, gy: number, gz: number, x: number, y: number, z: number, r: number) {
  return (gx - x) ** 2 + (gz - z) ** 2 <= r * r && gy - y <= GULL_SNATCH_DOWN && gy - y >= -0.5;
}

// ---------------------------------------------------------------- droppings, dropped loot
/** A dropping falls in steps of this many seconds (it's fast: no tunnelling through a roof). */
export const DROP_SUBSTEP = 1 / 60;

/**
 * One step of something a gull let go of, falling: a dropping, or loot. Against the static town
 * only. Returns 1 once it lands on a floor, 2 if it hit a wall (it slides down it from then on, its
 * sideways speed gone), 0 still falling. Shared by the server and every client watching, so they
 * all see it land in the same place.
 */
export function stepDrop(d: GrenadeLike, dt: number): number {
  const prevY = d.y;
  d.vy -= GRAVITY * dt;
  d.x += d.vx * dt;
  d.y += d.vy * dt;
  d.z += d.vz * dt;
  const yq = Math.max(prevY, d.y);
  _g.x = d.x; _g.z = d.z;
  let hit = 0;
  if (collideBody(_g, d.y, yq, 0.1, 0.2)) {
    d.x = _g.x; d.z = _g.z;
    d.vx = 0; d.vz = 0;
    hit = 2;
  }
  const floor = groundHeight(d.x, d.z, yq);
  if (d.y <= floor) { d.y = floor; d.vy = 0; return 1; }
  return hit;
}

/** Where something let go of at `d` lands (and after how many seconds), stepping `stepDrop` to the floor (at most 6 s). */
export function dropLanding(d: GrenadeLike): { x: number; y: number; z: number; t: number } {
  const s = { ...d };
  let t = 0;
  while (t < 6) {
    t += DROP_SUBSTEP;
    if (stepDrop(s, DROP_SUBSTEP) === 1) break;
  }
  return { x: s.x, y: s.y, z: s.z, t };
}

/** How far the front wheels turn at full lock (rad), rolling at `vF` (m/s): less, the faster. */
export function steerLock(vF: number): number {
  return Math.max(CAR_STEER_MIN, CAR_STEER_MAX / (1 + (vF / CAR_STEER_FALL) ** 2));
}

/**
 * How far the front wheels are turned (rad, + = left) with the steering at `steer` (−1..1, eased
 * from the stick), rolling at `vF` and sliding sideways at `vL` (m/s, + = left), turning at
 * `yawRate`, axles `axle` m from the middle. The lock shrinks with speed, and going forward the
 * wheels also turn toward where the tail slides (CAR_COUNTER). The step drives with this; the
 * wheels are drawn with it.
 */
export function wheelAngle(steer: number, vF: number, vL: number, yawRate: number, axle: number): number {
  let d = steer * steerLock(vF);
  if (vF > 1) {
    const tail = Math.atan2(vL - yawRate * axle, vF);
    const past = Math.max(0, Math.abs(tail) - CAR_COUNTER_FROM) * Math.sign(tail);
    d += CAR_COUNTER * past * Math.min(1, (vF - 1) / 4);
  }
  return clamp(d, -CAR_STEER_MAX, CAR_STEER_MAX);
}

/**
 * The CarLight bits of a car its driver just stepped with `cmd` (the pedals as `stepDriving`
 * reads them, including S holding the car at a halt): the server sends them with the car, and
 * the driver's own client works them out from its prediction.
 */
export function carLights(p: PlayerSim, cmd: InputLike): number {
  if (p.mode !== Mode.Driving) return 0;
  const vF = p.vx * Math.sin(p.yaw) + p.vz * Math.cos(p.yaw);
  const brake = (cmd.throttle < 0 && (vF > 0.3 || p.timer > 0)) || (cmd.throttle > 0 && vF < -0.3);
  return (brake ? CarLight.Brake : 0) | (cmd.throttle < 0 && !brake ? CarLight.Reverse : 0) | (cmd.jump ? CarLight.Handbrake : 0);
}

/** The world yaw a post falls toward (see `poleFall`). */
export const poleFallYaw = (fall: number) => (fall / 256) * Math.PI * 2;

// ---------------------------------------------------------------- grenades
export interface GrenadeLike { x: number; y: number; z: number; vx: number; vy: number; vz: number }

/** A stink bomb flies in sub-steps of this many seconds (the server's step makes two). */
export const GRENADE_SUBSTEP = 1 / 60;

/** Sub-steps from the throw until it goes off. */
export const GRENADE_FUSE_SUBSTEPS = Math.round(GRENADE_FUSE_MS / 1000 / GRENADE_SUBSTEP);

/** Release height above the thrower's feet (m), and how far ahead of them. */
const RELEASE_UP = 1.3, RELEASE_AHEAD = 0.6;

/** On open ground the bounces carry it about this much further than its first landing. */
const BOUNCE_CARRY = 1.4;

/**
 * Launch state of a stink bomb thrown toward `aim`, wound up to `power` (0..1): lobbed to
 * come to rest, on open ground, about GRENADE_MIN_DIST (a tap) to GRENADE_MAX_DIST (full
 * power) metres away, the harder ones arcing higher. Computed inside the shared step
 * (`ctx.thrown`), so the server's grenade and the thrower's predicted one start from the
 * same numbers.
 */
export function grenadeLaunch(p: { x: number; y: number; z: number; vx: number; vz: number; mode: number }, aim: number, power: number): GrenadeLike {
  const dx = Math.sin(aim), dz = Math.cos(aim);
  const k = clamp(power, 0, 1);
  const d = GRENADE_MIN_DIST + (GRENADE_MAX_DIST - GRENADE_MIN_DIST) * k;
  const vy = GRENADE_THROW_UP * (0.8 + 0.4 * k);
  const flight = (vy + Math.sqrt(vy * vy + 2 * GRAVITY * RELEASE_UP)) / GRAVITY;
  const speed = Math.max(0, d - RELEASE_AHEAD) / BOUNCE_CARRY / flight;
  const bvx = p.mode === Mode.Driving ? p.vx : 0, bvz = p.mode === Mode.Driving ? p.vz : 0;
  return {
    x: p.x + dx * RELEASE_AHEAD, y: p.y + RELEASE_UP, z: p.z + dz * RELEASE_AHEAD,
    vx: dx * speed + bvx, vy, vz: dz * speed + bvz,
  };
}

const _g: XZ = { x: 0, z: 0 };

/**
 * Ballistic stink bomb with bounces, against the static map only (cars and people don't stop
 * it). Shared by the server, the thrower's predicted one and `grenadePath`. Returns how hard
 * it hit the ground or a wall this step (m/s into it), 0 for nothing.
 */
export function stepGrenade(g: GrenadeLike, dt: number): number {
  const sub = dt > 0.02 ? 2 : 1;
  const h = dt / sub;
  let hit = 0;
  for (let i = 0; i < sub; i++) {
    g.vy -= GRAVITY * h;
    const prevY = g.y;
    g.x += g.vx * h;
    g.y += g.vy * h;
    g.z += g.vz * h;
    // (falling fast past a roof's edge, it's over the roof: see `stepFoot`)
    const yq = Math.max(prevY, g.y);
    _g.x = g.x; _g.z = g.z;
    if (collideBody(_g, g.y, yq, GRENADE_RADIUS, 2 * GRENADE_RADIUS, _xz)) {
      g.x = _g.x; g.z = _g.z;
      const nl = Math.hypot(_xz.x, _xz.z) || 1;
      const nx = _xz.x / nl, nz = _xz.z / nl;
      const vn = g.vx * nx + g.vz * nz;
      if (vn < 0) {
        g.vx -= 1.6 * vn * nx; g.vz -= 1.6 * vn * nz;
        if (-vn > hit) hit = -vn;
      }
    }
    // up into a floating slab: it bounces back down
    if (g.vy > 0) {
      const ceil = ceilingAbove(g.x, g.z, prevY) - GRENADE_RADIUS;
      if (g.y > ceil) { g.y = ceil; g.vy = -g.vy * 0.3; }
    }
    const floor = groundHeight(g.x, g.z, yq) + GRENADE_RADIUS;
    if (g.y < floor) {
      g.y = floor;
      if (g.vy < 0) {
        if (-g.vy > hit) hit = -g.vy;
        g.vy = -g.vy * 0.42;
      }
      if (g.vy < 1) g.vy = 0;
      g.vx *= 0.72; g.vz *= 0.72;
    }
  }
  return hit;
}

/** A stink bomb's whole flight: see `grenadePath`. */
export interface GrenadePath {
  /** Its position (x, y, z) after each sub-step, from the launch (index 0) on. */
  xyz: Float32Array;
  /** How many positions `xyz` holds (the launch plus one per sub-step). */
  n: number;
  /** The bounces worth a sound and a squash, in pairs: sub-step index, impact speed (m/s). */
  bounces: number[];
  /** The sub-step from which it lies still (`n - 1` if it never does). */
  still: number;
}

export function newGrenadePath(): GrenadePath {
  return { xyz: new Float32Array((GRENADE_FUSE_SUBSTEPS + 1) * 3), n: 0, bounces: [], still: 0 };
}

const _gp: GrenadeLike = { x: 0, y: 0, z: 0, vx: 0, vy: 0, vz: 0 };

/**
 * Where a stink bomb launched with `g` (left as it is) will be, sub-step by sub-step, for
 * `steps` sub-steps (by default until its fuse runs out): exactly the server's integration,
 * two sub-steps per fixed step. It only ever meets the static map, so this is its future: the
 * last point is where it goes off. The aim preview, the danger ring and the bounce sounds all
 * read it.
 */
export function grenadePath(g: GrenadeLike, out: GrenadePath = newGrenadePath(), steps = GRENADE_FUSE_SUBSTEPS): GrenadePath {
  const s = _gp;
  s.x = g.x; s.y = g.y; s.z = g.z; s.vx = g.vx; s.vy = g.vy; s.vz = g.vz;
  const n = Math.max(0, Math.min(GRENADE_FUSE_SUBSTEPS, Math.floor(steps)));
  const xyz = out.xyz;
  xyz[0] = s.x; xyz[1] = s.y; xyz[2] = s.z;
  out.bounces.length = 0;
  out.still = n;
  for (let i = 1; i <= n; i++) {
    const hit = stepGrenade(s, GRENADE_SUBSTEP);
    xyz[i * 3] = s.x; xyz[i * 3 + 1] = s.y; xyz[i * 3 + 2] = s.z;
    if (hit > 1.5) out.bounces.push(i, hit);
    if (out.still === n && s.vy === 0 && s.vx * s.vx + s.vz * s.vz < 1e-4) out.still = i;
  }
  out.n = n + 1;
  return out;
}

type NpcBody = { x: number; y: number; z: number; vx: number; vy: number; vz: number };

const _fp: XZ = { x: 0, z: 0 };

const _fn: XZ = { x: 0, z: 0 };

/**
 * One step of a townsperson's flight (a car, a slap or a blast sent them flying): off walls,
 * bouncing off the ground. The server flies them with it and every client reckons them (and its
 * own run-overs) with it, so they all fly the same path, whatever their step. Returns true once
 * they've come to rest.
 */
export function stepNpcFlight(n: NpcBody, dt: number): boolean {
  const vy0 = n.vy, prevY = n.y;
  n.vy -= GRAVITY * dt;
  n.x += n.vx * dt;
  // (exact under gravity whatever the step, so a 16 ms reckon follows a 1/30 s server)
  n.y += (vy0 + n.vy) * 0.5 * dt;
  n.z += n.vz * dt;
  // (over a roof's edge it was over a moment ago, it lands on the roof)
  const yq = Math.max(prevY, n.y);
  _fp.x = n.x; _fp.z = n.z;
  if (collideBody(_fp, n.y, yq, 0.35, 1.7, _fn)) {
    n.x = _fp.x; n.z = _fp.z;
    const nl = Math.hypot(_fn.x, _fn.z) || 1;
    const vn = (n.vx * _fn.x + n.vz * _fn.z) / nl;
    if (vn < 0) { n.vx -= (1.5 * vn * _fn.x) / nl; n.vz -= (1.5 * vn * _fn.z) / nl; }
  }
  const floor = groundHeight(n.x, n.z, yq);
  if (n.y > floor) return false;
  n.y = floor;
  if (n.vy < -5) {
    n.vy = -n.vy * 0.35;
    n.vx *= 0.6; n.vz *= 0.6;
    return false;
  }
  n.vy = 0; n.vx = 0; n.vz = 0;
  return true;
}

/** Client-side dead reckoning for server-driven pedestrians (`Predict` reckon mode). */
export function stepNpcReckon(n: NpcBody, dt: number) {
  if (n.y > 0.01 || n.vy !== 0) stepNpcFlight(n, dt);
  else { n.x += n.vx * dt; n.z += n.vz * dt; }
}