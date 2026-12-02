import type { GameState as GenGameState } from "../net/cyg.gen.ts";

/**
 * The shapes the client works with. On cyg-server nothing here is a schema class: `net/CygNet`
 * decodes the room's flat entity-id blocks (see `room/src/ids.rs`) into these plain objects, with
 * the same field names the original Colyseus schema had (so ids are strings again, and
 * `yawRate`/`lidOff`/`bornMs` are camelCase). The wire names are in `net/wire.ts`.
 */

/** `StateView` tag of the fields only an entity's owner is sent (`coyote`, `stench`, `aoi`). */
export const OWNER = 1;

/**
 * One input frame per fixed step. Flat primitives only: everything the shared step reads comes
 * from here, so the client replays exactly what the server decodes (`Cmd::Frame` on the wire).
 */
export interface PlayerInput {
  /** World-space movement direction × 100 (camera-relative on the client). */
  mx: number;
  mz: number;
  /** Driving: W/S × 100. */
  throttle: number;
  /** Driving: A/D × 100 (+ = right). */
  steer: number;
  /** World yaw the mouse points at. */
  aim: number;
  /** How far up (1/AIM_Q rad; negative: down) a shot flies. Only a step that fires reads it. */
  pitch: number;
  /** …and whether the shot leaves from the crosshair's line over the raccoon's back. */
  eye: boolean;
  fire: boolean;
  /** G (or LT on foot), held: winding up a stink bomb. Letting go throws it. */
  nade: boolean;
  /** Jump on foot, handbrake while driving. */
  jump: boolean;
  sprint: boolean;
  /** E: enter / steal / exit a car (edge-triggered, buffered on the client). */
  use: boolean;
  /** Desired weapon slot. */
  weapon: number;
}

export const newPlayerInput = (): PlayerInput => ({
  mx: 0, mz: 0, throttle: 0, steer: 0, aim: 0, pitch: 0, eye: false, fire: false, nade: false, jump: false, sprint: false, use: false, weapon: 0,
});

export interface Player {
  // ---- simulated by the shared step (mirrored by the client reconciler) ----
  x: number; y: number; z: number;
  vx: number; vy: number; vz: number;
  yaw: number;
  mode: number;
  veh: number;
  lx: number; ly: number; lz: number; lyaw: number;
  steer: number;
  yawRate: number;
  grounded: boolean;
  weapon: number;
  ammo1: number; ammo2: number; ammo3: number; ammo4: number;
  cd: number;
  timer: number;
  zoomies: number;
  charge: number;
  coyote: number;
  stench: number;
  // ---- server-owned / presentation only ----
  aim: number;
  name: string;
  look: number;
  hp: number;
  life: number;
  /** Whose surroundings this client is sent: its own id, or whoever it spectates ("" until known). */
  aoi: string;
}

export interface PlayerInfo {
  name: string;
  look: number;
  connected: boolean;
  status: number;
  place: number;
  wins: number;
  /** Id credited with knocking this player out of the round ("" nobody). */
  killedBy: string;
  roundKills: number;
  kills: number;
  deaths: number;
  score: number;
}

/** The fumes: the circle closing from (x0, z0, r0) to (x1, z1, r1) between `shrinkAt` and `doneAt` (room ms). */
export interface Zone {
  x0: number; z0: number; r0: number;
  x1: number; z1: number; r1: number;
  shrinkAt: number; doneAt: number;
  stage: number;
}

export interface Round {
  phase: number;
  number: number;
  goAt: number;
  endsAt: number;
  stopAt: number;
  pace: number;
  entrants: number;
  alive: number;
  /** Id of the last raccoon standing ("" with nobody left: a draw). */
  winner: string;
  winnerName: string;
  zone: Zone;
}

/** The scalar fields the shared step reads and writes (reconciler `fields`). */
export const SIM_FIELDS = [
  "x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh", "lx", "ly", "lz", "lyaw", "steer", "yawRate",
  "grounded", "weapon", "ammo1", "ammo2", "ammo3", "ammo4", "cd", "timer", "zoomies", "charge", "coyote", "stench",
] as const;

export interface Car {
  id: number;
  kind: number;
  paint: number;
  x: number; y: number; z: number;
  vx: number; vz: number;
  yaw: number;
  steer: number;
  lights: number;
  /** Id of the player driving, "npc" for traffic AI, "" when empty. */
  driver: string;
  hp: number;
  /** 0 ok, 1 burning, 2 wreck. */
  state: number;
  siren: boolean;
}

export interface Npc {
  x: number; y: number; z: number;
  vx: number; vy: number; vz: number;
  yaw: number;
  state: number;
  look: number;
}

export interface Pickup {
  x: number; y: number; z: number;
  kind: number;
  active: boolean;
  loose: boolean;
  carrier: string;
  ox: number; oy: number; oz: number;
  at: number;
}

export interface Garbage {
  phase: number;
  x: number; z: number; yaw: number;
  at: number;
  truck: number;
}

export interface Bin {
  lidOff: boolean;
  lidYaw: number;
}

export interface Grenade {
  x: number; y: number; z: number;
  vx: number; vy: number; vz: number;
  owner: string;
  seq: number;
  bornMs: number;
}

/**
 * What each kind of entity is on this client (the game's own shapes: ids are strings, enums are numbers).
 * The keys are the generated `Kind | Singleton` of `cyg.gen.ts`: leave one out, or add one the room does
 * not have, and `GameState` below stops compiling.
 */
export interface GameEntities {
  players: Player;
  cars: Car;
  npcs: Npc;
  pickups: Pickup;
  bins: Bin;
  /** Fallen lamp posts → which way (256ths of a turn). */
  poles: number;
  /** Manholes with their lids off → which way the lid fell (256ths of a turn). */
  manholes: number;
  grenades: Grenade;
  roster: PlayerInfo;
  round: Round;
  garbage: Garbage;
}

/** What the room has synced to this client. Keys are the entity's index in its kind, as strings. */
export type GameState = GenGameState<GameEntities>;
