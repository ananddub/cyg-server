// Types, constants and pure helpers of the Game, split out of Game.ts.
import { NetRoom } from "../net/CygNet.ts";
import { EMPTY_WORLD } from "../net/PredictWasm.ts";
import { stepEvents } from "../net/stepEvents.ts";
import { Predict, type SpawnHandle } from "../net/Predict.ts";
import { Container3D } from "@pixi/3d";
import { GRENADE_FUSE_MS, WEAPONS } from "../shared/constants.js";
import { type Car, type Grenade, type Npc, type Player } from "../shared/schema.js";
import { GRENADE_SUBSTEP, stepGrenade, type GrenadeLike, type GrenadePath, type PlayerSim, type RunOver } from "../shared/kinematics.js";
import { CAR_ICONS, WEAPON_ICONS, type IconName } from "./icons.js";
import { HeldTimeline } from "./net/HeldTimeline.js";
import { CarView } from "./views/CarView.js";
import { CharacterView, type CharState } from "./views/CharacterView.js";
import { GullView } from "./views/GullView.js";

export type GameRoom = NetRoom;

export interface CarEntry {
  car: Car;
  view: CarView;
  /** Render-source blend when switching between my prediction and the network stream. */
  ox: number; oz: number; oyaw: number;
  mine: boolean;
  /**
   * The car I just stepped out of is drawn at stream + velocity × `leadS` (the stream's
   * lag behind my prediction, measured at the exit), so it keeps rolling forward from
   * where I left it instead of sliding back to where the stream still has it. `lead`
   * fades that projection in and out (0..1).
   */
  lead: number;
  leadS: number;
  leading: boolean;
  /** Low-passed stream velocity the projection uses (raw per-patch velocity is jittery). */
  lvx: number; lvz: number;
  pose: { x: number; y: number; z: number; yaw: number; vx: number; vz: number };
  key: string;
  /** Who sits at the wheel, on the interpolation timeline. */
  driver: HeldTimeline<string>;
  /** In this client's view (interest management); out of view, the entry is kept, hidden. */
  active: boolean;
  off: (() => void)[];
  /** Low-passed acceleration of the drawn car (roof surfers sway with it). */
  ax: number; az: number; pvx: number; pvz: number;
}

export interface Discrete { mode: number; veh: number; grounded: boolean }
/** A damage number we predict: raccoon `k` takes `d`, said over (x, y, z). */
export interface DamageNum { k: string; d: number; x: number; y: number; z: number }
export interface PlayerEntry {
  p: Player; view: CharacterView; lastHp: number; drawn: CharState | null; tl: HeldTimeline<Discrete>;
  active: boolean; off: (() => void)[];
  /** When (ms) we first drew this player out of the round and dead; their body becomes a tombstone. */
  outAt: number;
  tomb: Container3D | null;
  /** The mode they were last drawn in (-1: not yet): a change to Hidden is their dive into a can. */
  drawnMode: number;
  /** How far their last stink bomb was wound up (0..1), for the size of their throw. */
  windup: number;
  /** Where the cork of the stink bomb in their paw was last seen (their next throw leaves from there). */
  cork: { x: number; y: number; z: number } | null;
  /**
   * Just got up onto a roof or a ledge: how far below and beside it they were drawn the frame
   * before (in the platform's frame, so it rides along; for a ledge, the world's), glided away
   * from `at` (render ms) over `ms`. `plat`: it's a car's or a train's roof.
   */
  lift: { x: number; y: number; z: number; at: number; ms: number; plat: boolean } | null;
  /** The drawn state `lift` was measured from (it's measured once per climb, however often we draw). */
  liftFrom: CharState | null;
  /** Out of the round and flying about as a seagull: its view (made the first time). */
  gull: GullView | null;
  /** Someone else a train got to on our screen: their knock, as we run it (see `remoteTrainHit`). */
  trainHit: TrainHit | null;
  /** Handing them back to the stream after that: how far apart the two were, easing out. */
  trainBlend: { x: number; y: number; z: number; age: number } | null;
  /** This frame's name tag, placed once the camera has moved (see `placeLabels`). */
  tag: TagAt;
}
/**
 * A name tag to place: over (x, y, z) by `lift`, seen if a sight line reaches `top` up
 * (a raccoon in car `car`, -1: none), or `gull`'s one at y + `top`.
 */
export interface TagAt { due: boolean; hidden: boolean; gull: boolean; x: number; y: number; z: number; lift: number; top: number; car: number }
/**
 * A remote raccoon run over by a train, from the frame the train (drawn at renderNow) reaches
 * them as drawn: our own copy of their body, stepped by the shared step from there. `time`: the
 * render ms it's stepped to, `prev`: where it was a step before (drawn between the two), `at`: when
 * it was hit, `seen`: the stream has shown the knock since.
 */
export interface TrainHit { sim: PlayerSim; prev: { x: number; y: number; z: number }; time: number; at: number; seen: boolean }
/** What the newest predicted step did beyond the 27 fields (see `net/stepEvents.ts`). */
export interface StepNotes { picked: string; hole: number; poop: GrenadeLike | null }
/** What a remote body's knock collides with: the town itself (cars, loot and the rest stay the server's word). */
export const BARE_WORLD = EMPTY_WORLD;
/** A train hit the server never confirms is let go of this long (ms) past the interpolation delay and a round trip. */
export const TRAIN_HIT_GRACE = 250;
/** Handing a body back to the stream takes this long (s). */
export const TRAIN_BLEND_S = 0.3;
export interface NpcEntry {
  npc: Npc; view: CharacterView; yaw: number; lastState: number; drawn: { x: number; y: number; z: number }; active: boolean;
  /** A car ran them over: flying our way, in step with that car as drawn here (see `NpcFlight`). */
  flight: NpcFlight | null;
  /** Drawn at the server's reckon plus this offset, easing out (see `handOver`). */
  blend: NpcBlend | null;
}
/**
 * A townsperson a car ran over, flying our way until the server's flight takes over: launched
 * at `t0` (server ms) from (x, y, z), and stepped (to `t`) the way `Predict` reckons the server's.
 * - Our own car's (`ranOver`, `mine`): `t` is when in the input's step our car reached them
 *   (`RunOver.at`), and the server starts its flight just as far in (`Pedestrians.launchFrom`),
 *   so the two run together.
 * - Anyone else's (`splat`): `wait` holds them until that car, drawn here a moment in the past,
 *   gets to them; the flight then plays from its start, `lag` ms behind, and catches up.
 * `off`: it has taken off (until then they stay as they were: `pose0`). `born`: local ms, to
 * give up on it.
 */
export interface NpcFlight {
  x: number; y: number; z: number; vx: number; vy: number; vz: number; t0: number; t: number;
  off: boolean; lag: number; wait: { car: number; until: number } | null; pose0: CharState["pose"]; mine: boolean; born: number;
}
export interface NpcBlend { x: number; y: number; z: number; age: number }
/** Our flights step like `Predict` reckons (its default sub-step, ms). */
export const FLIGHT_SUBSTEP = 16;
/** A flight the server never settled lands back where it has them after this long (ms). */
export const FLIGHT_GIVE_UP = 1200;
/** Someone else's run-over waits at most this long (ms) for their car, as drawn here, to get there. */
export const FLIGHT_WAIT = 250;
/** A flight drawn behind the present catches up by this much of its own pace (it plays 1.6x). */
export const FLIGHT_CATCH_UP = 0.6;
export const NPC_XYZ = ["x", "y", "z"] as const;
export interface PickupEntry {
  /** The trash can stays put; its lid flips open while it's empty. Loose loot has none. */
  can: Container3D | null; item: Container3D; key: string;
  lid: Container3D | null; open: number;
  /** Loose loot: when (server ms) we saw it set off on the flight that lands at its `at`, and from where (a gull's feet, as drawn, or its `ox, oy, oz`). */
  fly: { t0: number; x: number; y: number; z: number } | null;
}

/**
 * A stink bomb our own predicted step let go of: a sim-born predicted event (`throws`), keyed
 * by the input that let go of it (the server stamps its grenade with the same `seq`).
 */
export interface Throw {
  tick: number;
  launch: GrenadeLike;
  /** How wound up it was (0..1). */
  power: number;
  /** Its predicted flight, until the server's grenade takes over (or it fizzles). */
  handle?: SpawnHandle<Ghost, GrenadeData>;
}

/**
 * A predicted stink bomb in flight, before the server's arrives. It's stepped in the server's
 * own sub-steps (friction is per sub-step: frame-sized steps would stop it short; `acc` is the
 * time not stepped yet), so it's where it would fizzle out. It's drawn from its exact path.
 */
export interface Ghost extends GrenadeLike {
  seq: number;
  acc: number;
}

/** Each stink bomb's own render state (the spawn store's per-entry `data`). */
export interface GrenadeData {
  /** Its path (bounces, where it goes off), and the flight time (s) its first point is at. */
  path: GrenadePath | null;
  t0: number;
  /** serverNow() when we threw it (ours): its flight time runs on our own timeline. 0: not ours. */
  at: number;
  /** Drawn yet: a remote raccoon's arm comes over the moment theirs appears. */
  shown: boolean;
  /**
   * Ours, once the server's has arrived: is the server's still on our path (checked against
   * every new snapshot, and when the snapshot was)? Then we keep drawing our exact path.
   */
  onPath: boolean;
  checkedAt: number;
  /** The paw it left (the cork, cocked behind the head): it's drawn easing out of it at first. */
  from: { x: number; y: number; z: number } | null;
}

/** A stink bomb's first this-many seconds are drawn easing from the paw onto its path. */
export const RELEASE_S = 0.12;
/** A climb puts you straight onto the roof; it's drawn as a scramble up over this long (ms). */
export const CLIMB_GLIDE_MS = 230;

/**
 * Is a stink bomb at (g.x, g.y, g.z) where `path` has it about `t` s into its flight (a few
 * sub-steps either way, for when exactly the snapshot was taken)?
 */
export function onPathAt(g: GrenadeLike, path: GrenadePath, t: number): boolean {
  const c = Math.round(t / GRENADE_SUBSTEP), xyz = path.xyz;
  for (let i = Math.max(0, c - 6); i <= Math.min(path.n - 1, c + 6); i++) {
    if (Math.abs(xyz[i * 3] - g.x) + Math.abs(xyz[i * 3 + 1] - g.y) + Math.abs(xyz[i * 3 + 2] - g.z) < 0.02) return true;
  }
  return false;
}

/** Where `path` puts it `t` s into its flight (between sub-steps), into `out`. */
export function pathAt(path: GrenadePath, t: number, out: { x: number; y: number; z: number }) {
  const s = Math.max(0, Math.min(path.n - 1, t / GRENADE_SUBSTEP));
  const i = Math.min(path.n - 2, Math.floor(s)), f = s - i, a = i * 3, xyz = path.xyz;
  out.x = xyz[a] + (xyz[a + 3] - xyz[a]) * f;
  out.y = xyz[a + 1] + (xyz[a + 4] - xyz[a + 1]) * f;
  out.z = xyz[a + 2] + (xyz[a + 5] - xyz[a + 2]) * f;
  return out;
}

/**
 * Steps a stink bomb on by `dt` s. A predicted one goes in fixed sub-steps (a hitch just means
 * more of them); a server one being reckoned (no `acc`) is already handed sub-steps.
 */
export function stepThrown(g: Ghost | Grenade, dt: number) {
  if (!("acc" in g)) { stepGrenade(g, dt); return; }
  g.acc += Math.min(dt, GRENADE_FUSE_MS / 1000);
  while (g.acc >= GRENADE_SUBSTEP) {
    stepGrenade(g, GRENADE_SUBSTEP);
    g.acc -= GRENADE_SUBSTEP;
  }
}

/** Kill-feed icon for a death cause (`carKind` for "Bumper"). */
export function causeIcon(cause: string, carKind?: number): IconName {
  const w = WEAPONS.findIndex((d) => d.name === cause);
  if (w >= 0) return WEAPON_ICONS[w];
  if (cause === "Bumper") return CAR_ICONS[carKind ?? 0] ?? "car_hatch";
  if (cause === "train") return "train_loco";
  if (cause === "zone") return "fumes";
  return "boom";
}

/** How the kill feed words a death nobody gets credit for, by cause. */
export const KILL_VERBS: Record<string, string> = {
  zone: "got fumigated",
  train: "got choo-chooed",
  Bumper: "got flattened",
  "Car bomb": "went kaboom",
};

/** The behind-the-back camera: radians turned per pixel of mouse, and per second at full stick. */
export const LOOK_SENS = 0.0024;
export const PAD_LOOK_YAW = 3.2, PAD_LOOK_PITCH = 1.8;
/** How far out (m) the crosshair's ray looks for something to aim at; past it (the sky), the aim is that far along it. */
export const AIM_REACH = 200;
/**
 * Where the camera picked with C is kept. (It was `ttm:camera` while overhead was the default;
 * a new name, so a choice made then doesn't hold anyone in the old default.)
 */
export const CAMERA_KEY = "ttm:cam";
/** The minimap's outline of what's on screen reaches this far out from the camera at most (m). */
export const SEEN_MAX = 120;
/** Fog (m) and tilt-shift overhead, and behind the back (where it's only a hint of distance blur). */
export const TOP_FOG = { near: 140, far: 360 }, BEHIND_FOG = { near: 45, far: 210 };
/** The fog's colour, which the sky also pales to at the horizon (so far streets melt into it). */
export const FOG_COLOR = 0xd6efff;
/** Which way the sunlight travels (the sky paints the sun the other way, over the shadows). */
export const SUN_RAY = { x: -0.45, y: -1, z: -0.6 };
/** Tilt-shift blur at full strength, in CSS px (the effect takes physical pixels). */
export const TOP_TILT_BLUR = 3.5;
export const BEHIND_TILT = { near: 45, far: 140, blur: 1.5 };

/** What townsfolk yell when a raccoon causes trouble nearby. */
export const BARKS = ["RACCOON!", "MY SANDWICH!", "call pest control!", "EEK!", "not the bins!", "TRASH BANDIT!", "it has a GUN?!", "my LUNCH!"];

/** Model floating over a pickup, by kind (weapons; snacks are one of `FOODS`, the zoomies a coffee). */
export const PICKUP_MODELS = ["wpn_pistol", "wpn_pistol", "wpn_smg", "wpn_shotgun", "wpn_grenade"];
/** How big each pickup floats (the models are hand-sized), and how much higher than a snack (clear of the lid). */
export const PICKUP_SCALES = [2.6, 2.6, 2.6, 2, 2];
export const PICKUP_LIFT = [0.08, 0.08, 0.08, 0.08, 0.13];
export const FOODS = ["food_pizza", "food_donut"];
