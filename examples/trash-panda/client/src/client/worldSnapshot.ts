// What the predicted step reads about the world, frozen for one command.
import { type WorldCar, type WorldNpc, type WorldPickup, type WorldSnapshot } from "../net/PredictWasm.ts";
import { CAR_TYPES, GarbagePhase, Mode, NpcState, PLAYER_MAX_HP } from "../shared/constants.js";
import { crateOf } from "../shared/garbage.js";
import { sewerFlooded } from "../shared/sewer.js";
import { CITY } from "../shared/map.js";
import type { Game } from "./Game.js";
import { NPC_XYZ } from "./gameTypes.js";

const MAX_CARS = 16, MAX_PICKUPS = 32, MAX_BINS = 16, MAX_POLES = 64, MAX_HOLES = 16, MAX_NPCS = 16;

/** `String(i)` for every lamp post, once: the synced `poles` set is keyed by string. */
const POLE_KEYS: string[] = CITY.poles.map((_, i) => String(i));

const blankCar = (): WorldCar => ({ id: 0, kind: 0, flags: 0, x: 0, z: 0, yaw: 0, vx: 0, vz: 0, half_w: 0, half_l: 0, roof: 0 });
const blankPickup = (): WorldPickup => ({ id: 0, kind: 0, flags: 0, x: 0, y: 0, z: 0 });
const blankNpc = (): WorldNpc => ({ key: 0, x: 0, y: 0, z: 0 });

/**
 * Everything `worldSnapshot` fills, allocated once and reused every command: the entry pools only
 * ever grow, the lists handed out are the same arrays (truncated), and the nearest-first sort of the
 * cars reads a `Float32Array` of squared distances instead of recomputing them in a comparator.
 * The snapshot is only valid until the next call; `encodeWorld` copies it into the frozen bytes.
 */
class WorldScratch {
  readonly out: WorldSnapshot = {
    server_time: 0, hp_full: 0, flooded: 0, frozen: 0,
    cars: [], pickups: [], blocked_bins: [], poles_down: [], open_manholes: [], npcs: [],
  };
  /** Car candidates in range (before the cap), nearest-first after the sort. */
  carPool: WorldCar[] = [];
  carDist = new Float32Array(64);
  pickupPool: WorldPickup[] = [];
  npcPool: WorldNpc[] = [];
  readonly blocked = new Set<number>();
  /** Make room in `carDist` (squared distance to the player of `carPool[i]`) for `n` entries. */
  grow(n: number) {
    if (n <= this.carDist.length) return;
    const bigger = new Float32Array(Math.max(n, this.carDist.length * 2));
    bigger.set(this.carDist);
    this.carDist = bigger;
  }
}
const scratch = new WorldScratch();

/** Is (x, z) within `r` of (mx, mz)? */
function near(x: number, z: number, mx: number, mz: number, r: number): boolean {
  const dx = x - mx, dz = z - mz;
  return dx * dx + dz * dz <= r * r;
}

/** Take the next pooled entry (growing the pool on first use). */
function slot<T>(pool: T[], n: number, make: () => T): T {
  return n < pool.length ? pool[n] : (pool[n] = make());
}

/**
 * What the predicted step reads about the world, frozen for one command (`predict::World` in
 * `trash-panda` (src/sim)): the room clock, the cars as the server rewinds them (the physics view), the
 * loot we can still grab, and the few dynamic facts the static town doesn't hold: bins with a lid
 * off or someone in them, lamp posts down, manholes open, the flood. Only what is near is sent.
 *
 * Allocation-free after warm-up: the returned object (and its lists) is reused by the next call.
 */
export function worldSnapshot(gm: Game, serverTime: number): WorldSnapshot {
  const me = gm.self;
  const mx = gm.me?.state.x ?? me.x, mz = gm.me?.state.z ?? me.z;
  const sc = scratch, w = sc.out, phys = gm.phys, state = gm.room.state;
  let nc = 0;
  for (const e of gm.cars.values()) {
    if (!e.active) continue;
    const c = e.car;
    const x = phys.value(c, "x"), z = phys.value(c, "z");
    if (!near(x, z, mx, mz, 30)) continue;
    const t = CAR_TYPES[c.kind];
    const o = slot(sc.carPool, nc, blankCar);
    o.id = c.id; o.kind = c.kind; o.flags = (c.driver !== "" ? 1 : 0) | (c.state === 2 ? 2 : 0);
    o.x = x; o.z = z; o.yaw = phys.value(c, "yaw"); o.vx = phys.value(c, "vx"); o.vz = phys.value(c, "vz");
    o.half_w = t.halfW; o.half_l = t.halfL; o.roof = t.roof;
    sc.grow(nc + 1);
    sc.carDist[nc++] = (x - mx) * (x - mx) + (z - mz) * (z - mz);
  }
  // the golden dumpster, once it's down: solid, as the server has it
  const g = state.garbage;
  if (g && (g.phase === GarbagePhase.Locked || g.phase === GarbagePhase.Open)) {
    const c = crateOf(g);
    if (near(c.x, c.z, mx, mz, 30)) {
      const o = slot(sc.carPool, nc, blankCar);
      o.id = c.id; o.kind = c.kind; o.flags = 2; o.x = c.x; o.z = c.z; o.yaw = c.yaw; o.vx = 0; o.vz = 0;
      o.half_w = c.halfW; o.half_l = c.halfL; o.roof = c.roof;
      sc.grow(nc + 1);
      sc.carDist[nc++] = (c.x - mx) * (c.x - mx) + (c.z - mz) * (c.z - mz);
    }
  }
  // nearest first (stable insertion sort: a handful of cars, and the distances are cached)
  const pool = sc.carPool, dist = sc.carDist;
  for (let i = 1; i < nc; i++) {
    const o = pool[i], d = dist[i];
    let j = i - 1;
    while (j >= 0 && dist[j] > d) { pool[j + 1] = pool[j]; dist[j + 1] = dist[j]; j--; }
    pool[j + 1] = o; dist[j + 1] = d;
  }
  const cars = w.cars, ncars = nc < MAX_CARS ? nc : MAX_CARS;
  cars.length = ncars;
  for (let i = 0; i < ncars; i++) cars[i] = pool[i];

  const pickups = w.pickups;
  let np = 0;
  for (const [id, pk] of state.pickups) {
    // a can we already looted (pending server confirmation) can't be grabbed again
    if (np >= MAX_PICKUPS) break;
    if (!pk.active || gm.pickupEvents.has(id) || !near(pk.x, pk.z, mx, mz, 12)) continue;
    const o = slot(sc.pickupPool, np, blankPickup);
    o.id = Number(id); o.kind = pk.kind; o.flags = pk.carrier ? 1 : 0; o.x = pk.x; o.y = pk.y; o.z = pk.z;
    pickups[np++] = o;
  }
  pickups.length = np;

  // a trash can is out of reach with its lid off, or with somebody we can see in it
  const blocked = sc.blocked;
  blocked.clear();
  for (const [k, b] of state.bins) if (b.lidOff) blocked.add(Number(k));
  for (const [sid, pe] of gm.players) {
    if (sid !== gm.room.sessionId && pe.active && pe.p.mode === Mode.Hidden) blocked.add(pe.p.veh);
  }
  const bins = w.blocked_bins;
  let nb = 0;
  for (const i of blocked) {
    if (nb >= MAX_BINS) break;
    if (i >= 0 && i < 65536) bins[nb++] = i;
  }
  bins.length = nb;

  // lamp posts down: the server's, and the ones our own car just knocked over (not yet settled)
  const poles = w.poles_down, cityPoles = CITY.poles;
  let nd = 0;
  for (let i = 0; i < cityPoles.length && nd < MAX_POLES; i++) {
    if (near(cityPoles[i].x, cityPoles[i].z, mx, mz, 30) && (state.poles.has(POLE_KEYS[i]) || gm.poleKnocks.has(i))) poles[nd++] = i;
  }
  poles.length = nd;

  const holes = w.open_manholes;
  let nh = 0;
  for (const k of state.manholes.keys()) { if (nh >= MAX_HOLES) break; holes[nh++] = Number(k); }
  holes.length = nh;

  // townsfolk a car can hit: on their feet or lying KO, reckoned to the input's time (where the server
  // rewinds them to); not one our own car already sent flying, whatever the server still says
  const npcs = w.npcs;
  let nn = 0;
  for (const [key, ne] of gm.npcs) {
    if (nn >= MAX_NPCS) break;
    const n = ne.npc;
    if (!ne.active || ne.flight || (n.state > NpcState.Flee && n.state !== NpcState.KO) || !near(n.x, n.z, mx, mz, 30)) continue;
    const p = gm.predict.readAt(n, NPC_XYZ, serverTime, gm.npcRead);
    const o = slot(sc.npcPool, nn, blankNpc);
    o.key = Number(key); o.x = p.x; o.y = p.y; o.z = p.z;
    npcs[nn++] = o;
  }
  npcs.length = nn;

  w.server_time = serverTime;
  w.hp_full = me.hp >= PLAYER_MAX_HP ? 1 : 0;
  w.flooded = sewerFlooded(state.round) ? 1 : 0;
  // the server freezes inputs that arrive before GO: predict the same, or the countdown rubber-bands every step
  w.frozen = state.round.goAt > 0 && serverTime < state.round.goAt ? 1 : 0;
  return w;
}
