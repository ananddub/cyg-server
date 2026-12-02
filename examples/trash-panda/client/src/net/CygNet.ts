/**
 * CygNet: Trash Panda Royale's netcode over `cyg-web` (the wasm-bindgen browser/Node client of
 * cyg-server). It joins the `town` room, decodes the room's flat entity-id blocks into the plain
 * `GameState` the game draws (`shared/schema.ts`), keeps a server clock, interpolates / dead-reckons
 * remote entities with `room.interpolate()` + `room.sample()` / `room.reckon()`, sends the 30 Hz
 * `Cmd::Frame` input as numbered commands, and rides out drops (`onDrop` / `onReconnect` / `Room.reconnect()`).
 * The wire protocol itself (typed `ServerMsg` + `onMessage(tag, ..)`, `room.input.Frame`, `room.msg.*`,
 * `TownOptions`, the `SCHEMA_HASH` join check, `GameState` / `StateHooks`, connect, entity tables) is
 * `cyg.gen.ts`, generated from the Rust schemas by `cyg build`; the raw `cyg-web` room stays behind it (`rawRoom`).
 *
 * No Colyseus anywhere. This file (and `wire.ts`, `Predict.ts`) are plain TypeScript with explicit
 * `.ts` imports and no DOM, so Node 22 runs them as is (the E2E test does).
 */
import { initCygWeb, rawRoom, SCHEMA_HASH, SchemaMismatchError, TownRoom, WIRE_NAME, type Room, type ServerMsgOf, type ServerMsgTag, type StateHooks, type TownOptions, type Transport } from "./cyg.gen.ts";
import type { NumKeys } from "../../../../../sdk/client/web/smooth.js";
import type { Bin, Car, GameEntities, GameState, Garbage, Grenade, Npc, Pickup, Player, PlayerInfo, PlayerInput, Round } from "../shared/schema.ts";
import { newPlayerInput } from "../shared/schema.ts";
import {
  convert, eidOf, FIELDS, frameArgs, GARBAGE_FIELDS, GARBAGE_ID, indexOf, kindOf, ROUND_FIELDS, ROUND_ID, ZONE_FIELDS,
  type Field, type Kind,
} from "./wire.ts";

export { initCygWeb, SCHEMA_HASH, SchemaMismatchError };
export type { Room, ServerMsgOf, ServerMsgTag, StateHooks, Transport };

/** Remote entities are drawn this far in the past (the server rewinds hit checks by the same amount). */
export const INTERP_DELAY_MS = 100;

/** Entity wrapper: the decoded object plus the wire id it came from (hidden, for `sample`/`reckon`). */
export const EID = Symbol("eid");
export const KIND = Symbol("kind");
type Entity = Record<string | symbol, any>;

/**
 * The server's clock, from `room.serverTime` / `room.renderTime` / `room.clockRoundTrip`: cyg-web pings
 * the clock by itself once seated, so there is nothing to estimate here. (`Room.ping` samples stay
 * as the debug panel's round-trip, for the smoothed figure and the jitter.)
 */
export class NetClock {
  private room: Room | null = null;
  private last = NaN;
  private rttEma = 0;
  private rtts: number[] = [];
  /** The local clock; replaceable (tests, fake time). */
  now: () => number = () => performance.now();

  bind(room: Room) { this.room = room; }
  /** A state packet stamped `serverMs` just arrived. */
  observe(serverMs: number) { this.last = serverMs; }

  /** A ping answered after `ms`. */
  sample(ms: number) {
    this.rtts.push(ms);
    if (this.rtts.length > 20) this.rtts.shift();
    this.rttEma = this.rttEma === 0 ? ms : this.rttEma * 0.8 + ms * 0.2;
  }

  get synced() { return this.room?.serverTime !== undefined; }
  /** Round trip, ms: the clock's own (the minimum of its recent probes), else the ping EMA. */
  rtt() { return this.room?.clockRoundTrip ?? this.rttEma; }
  smoothedRtt() { return this.rttEma || this.rtt(); }
  /** Spread of the recent round trips, ms. */
  jitter() {
    if (this.rtts.length < 2) return 0;
    const m = this.rtts.reduce((a, b) => a + b, 0) / this.rtts.length;
    return Math.sqrt(this.rtts.reduce((a, b) => a + (b - m) ** 2, 0) / this.rtts.length);
  }
  /** The server's clock now. */
  serverNow(): number { return this.room?.serverTime ?? 0; }
  /** Stamp of the newest state received. */
  lastServerTime() { return Number.isNaN(this.last) ? 0 : this.last; }
  /** Where remote entities are drawn: the server's present, behind by the interpolation delay and half the round trip. */
  renderNow() { return this.room?.renderTime ?? this.serverNow() - INTERP_DELAY_MS - this.rtt() / 2; }
}

type Cb = (...a: any[]) => void;

/** Output smoothing per entity kind, ms (the Colyseus original's `smoothMs`). */
export const SMOOTH_MS: Record<string, number> = { players: 30, cars: 25 };
/** Smoothed pose fields and the jump (m / rad) past which a change is a teleport, not eased. */
const SMOOTH_FIELDS: Record<string, number> = { x: 12, y: 12, z: 12, yaw: Math.PI * 2 };

/** Shortest signed arc, radians. */
function wrapPi(a: number): number {
  a = (a + Math.PI) % (2 * Math.PI);
  if (a < 0) a += 2 * Math.PI;
  return a - Math.PI;
}
interface StateTime { tick: number; serverTime: number }

/** The step a reconciler runs per frame and replays (`Predict.reconciler`). */
export class InputHandle {
  /** The frame being staged: write the fields, then `send()`. */
  data: PlayerInput = newPlayerInput();
  sentCount = 0;
  /**
   * How a frame goes out. The default sends it as a numbered command; the reconciler swaps in
   * `Prediction.command`, which sends AND steps the prediction with the same bytes.
   */
  transport: ((bytes: Uint8Array, cmd: PlayerInput) => number | undefined) | null = null;
  private readonly net: NetRoom;
  constructor(net: NetRoom) { this.net = net; }
  get tickRate() { return this.net.tickRate; }
  /** ms between patches (one per simulation step). */
  get patchRate() { return 1000 / this.net.tickRate; }
  get lastProcessed() { return this.net.ack.number; }
  get pendingCount() { return Math.max(0, this.sentCount - this.net.ack.number); }
  /** Send the staged frame as the next numbered `Cmd::Frame`; `undefined` while the link is down. */
  send(): number | undefined {
    const bytes = this.net.encodeFrame(this.data);
    const n = this.transport ? this.transport(bytes, { ...this.data }) : this.net.raw.sendCommand(bytes);
    if (n === undefined) return undefined;
    this.sentCount++;
    return n;
  }
}

export class NetRoom {
  readonly state: GameState;
  readonly clock = new NetClock();
  readonly input: InputHandle;
  /** The newest command ack the state has caught up with: `{ number, tick }`. */
  ack = { number: 0, tick: 0 };
  /** Fired after every state patch has been decoded into `state` (the reconciler's moment). */
  readonly afterState: Array<() => void> = [];
  /**
   * Fired once the host has acknowledged commands (after the state of their tick was applied): the
   * prediction is rebuilt on the server's player exactly then, so that is when a correction shows.
   */
  readonly afterAck: Array<() => void> = [];
  link: "ok" | "drop" | "left" = "ok";
  readonly sessionId: string;
  tickRate: number;

  private readonly addCbs = new Map<string, Cb[]>();
  private readonly removeCbs = new Map<string, Cb[]>();
  private readonly changeCbs = new Map<string, Cb[]>();
  private readonly listeners = new WeakMap<object, Map<string, Cb[]>>();
  private readonly springs = new WeakMap<Entity, Record<string, { v: number; t: number }>>();
  private readonly live = new Map<number, { obj: Entity; view: any; kind: Kind }>();
  private readonly acks: Array<{ number: number; tick: number }> = [];
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private readonly dropCbs: Cb[] = [];
  private readonly reconnectCbs: Cb[] = [];
  private readonly leaveCbs: Cb[] = [];
  /** Stats the debug panel shows. */
  stats = { patches: 0, entities: 0, drops: 0, reconnects: 0, /** EMA of the time a patch takes to decode into `state`, ms */ patchMs: 0 };

  /** The joined room with its typed schemas (`cyg.gen.ts`): `input`, `msg`, `onMessage`. */
  readonly gen: TownRoom;
  /** The wrapped cyg-web room: this netcode layer's own (interpolation, prediction, state decoding); the game uses `gen` / `cb`. */
  readonly raw: Room;
  constructor(gen: TownRoom) {
    this.gen = gen;
    const raw = (this.raw = rawRoom(gen));
    this.sessionId = gen.sessionId;
    this.tickRate = raw.tickRate ?? 30;
    this.state = newState();
    this.input = new InputHandle(this);
    this.setupInterpolation();
    this.hookState();
    this.hookLink();
    this.hookClock();
    this.hookAcks();
  }

  // ------------------------------------------------------------------ connect
  /** Join (or create) the `town` room with a name and an outfit. */
  static async connect(baseUrl: string, opts: { name: string; look?: number; room?: string; transport?: Transport; iceServers?: string[]; checkSchema?: boolean }): Promise<NetRoom> {
    // (WebRTC data channels when the browser has them and the server answers, else the game WebSocket)
    const options: TownOptions = { name: opts.name, look: opts.look };
    const gen = await TownRoom.join(baseUrl, { options, room: opts.room, transport: opts.transport, iceServers: opts.iceServers, checkSchema: opts.checkSchema });
    const net = new NetRoom(gen);
    try {
      await net.ready();
    } catch (e) {
      net.leave(); // a stale `cyg.gen.ts` (SchemaMismatchError) or a room that never answered: give the seat back
      throw e;
    }
    return net;
  }

  /** Resolves once the room's typed schemas (`room.input`, `room.msg`) arrived and our own player is in the state. */
  async ready(timeoutMs = 8000): Promise<void> {
    await this.gen.ready(timeoutMs, () => this.state.players.has(this.sessionId));
    this.tickRate = this.raw.tickRate ?? this.tickRate;
  }

  /** Where a remote entity is drawn: `x`, `yaw`… of an object in `state`, at `time` (default: the render time). */
  sampleAt<E extends object>(entity: E, field: NumKeys<E>, time = this.clock.renderNow(), smooth = false): number | undefined {
    const eid = (entity as Entity)[EID];
    if (eid === undefined) return undefined;
    const v = this.raw.sample(eid, WIRE_NAME[field] ?? field, time) ?? this.raw.reckon(eid, WIRE_NAME[field] ?? field, time) ?? undefined;
    return smooth && v !== undefined ? this.spring(entity as Entity, field, v, time) : v;
  }

  /**
   * Output damping of a remote player / car pose (the original's `smoothMs`: 30 players, 25 cars):
   * an exponential ease toward the sampled value that absorbs the 30 Hz patch micro-jitter. Teleports
   * (past the interpolation snap) jump; a second read at the same frame time returns the same value.
   */
  private spring(entity: Entity, field: string, target: number, time: number): number {
    const ms = SMOOTH_MS[entity[KIND] as string];
    const snap = SMOOTH_FIELDS[field];
    if (!ms || snap === undefined) return target;
    let per = this.springs.get(entity);
    if (!per) this.springs.set(entity, (per = {}));
    const s = per[field];
    if (!s) { per[field] = { v: target, t: time }; return target; }
    const dt = time - s.t;
    if (dt === 0) return s.v;
    const diff = field === "yaw" ? wrapPi(target - s.v) : target - s.v;
    if (dt < 0 || dt > 250 || Math.abs(diff) > snap) { s.v = target; s.t = time; return target; }
    s.v += diff * (1 - Math.exp(-dt / ms));
    s.t = time;
    return s.v;
  }

  /** Dead-reckoned: samples inside the history, extrapolated (at most 100 ms) past the newest one. */
  reckonAt<E extends object>(entity: E, field: NumKeys<E>, time = this.clock.renderNow()): number | undefined {
    const eid = (entity as Entity)[EID];
    if (eid === undefined) return undefined;
    const wire = WIRE_NAME[field] ?? field;
    return this.raw.reckon(eid, wire, time) ?? this.raw.sample(eid, wire, time) ?? undefined;
  }

  /** `Cmd::Frame` bytes of an input. */
  encodeFrame(d: PlayerInput): Uint8Array {
    return this.gen.input.Frame(...frameArgs(d));
  }

  // ------------------------------------------------------------------ messages
  /** Handle a server message by its `ServerMsg` tag (`"Shot"`, `"Hit"`, `"Kill"`…): the handler gets exactly that variant. */
  onMessage<T extends ServerMsgTag>(tag: T, cb: (m: ServerMsgOf<T>) => void) { this.gen.onMessage(tag, cb); }

  /** Tell the room something: `net.msg.Honk()`, `net.msg.Spectate({ target })`, `net.msg.Gull({ on })`, `net.msg.Taunt()`. */
  get msg() { return this.gen.msg; }

  onDrop(cb: Cb) { this.dropCbs.push(cb); }
  onReconnect(cb: Cb) { this.reconnectCbs.push(cb); }
  onLeave(cb: Cb) { this.leaveCbs.push(cb); }
  /** Leave for good (consented): the seat is freed at once. */
  leave() { this.stopPing(); this.raw.leave(true); }
  /** Take the seat back after a drop (the server holds it for 20 s). */
  async reconnect() { await this.raw.reconnect(); }

  // ------------------------------------------------------------------ state callbacks
  /**
   * The typed state callbacks (`StateHooks` of `cyg.gen.ts`, over the game's own entity types):
   * `onAdd` (also for what is already there), `onChange` (after a patch changed the entity), `onRemove`, `listen` (one field).
   */
  readonly cb: StateHooks<GameEntities> = {
    onAdd: (kind, fn) => {
      push(this.addCbs, kind, fn);
      for (const [k, v] of [...this.coll(kind)]) fn(v as never, k);
    },
    onChange: (kind, fn) => push(this.changeCbs, kind, fn),
    onRemove: (kind, fn) => push(this.removeCbs, kind, fn),
    listen: (obj, field, fn) => {
      let m = this.listeners.get(obj);
      if (!m) this.listeners.set(obj, (m = new Map()));
      let l = m.get(field);
      if (!l) m.set(field, (l = []));
      l.push(fn);
      return () => { const i = l.indexOf(fn); if (i >= 0) l.splice(i, 1); };
    },
  };

  private coll(kind: Kind): Map<string, unknown> { return this.state[kind]; }

  // ------------------------------------------------------------------ internals
  private setupInterpolation() {
    const o = { delay: INTERP_DELAY_MS, extrapolate: 100 };
    // positions teleport past a threshold (a respawn, a car dragged back), platform-local offsets jump on mount
    this.raw.interpolate({ x: { snap: 12 }, y: { snap: 12 }, z: { snap: 12 }, lx: { snap: 8 }, ly: { snap: 8 }, lz: { snap: 8 } }, o);
    // facings take the short way round the seam
    this.raw.interpolate({ yaw: { angle: "radians" }, aim: { angle: "radians" }, lyaw: { angle: "radians" } }, o);
    this.raw.interpolate(["vx", "vy", "vz", "steer", "yaw_rate", "charge"], o);
  }

  private hookState() {
    this.raw.state.onAdd((view: any, id: number) => this.added(id, view), true);
    this.raw.state.onRemove((_v: any, id: number) => this.removed(id));
    this.raw.onStateChange(() => this.patch());
  }

  private added(id: number, view: any) {
    const kind = kindOf(id);
    if (!kind) return;
    if (kind === "round" || kind === "garbage") {
      this.fill(kind === "round" ? this.state.round : this.state.garbage, view, kind === "round" ? ROUND_FIELDS : GARBAGE_FIELDS);
      if (kind === "round") this.fill(this.state.round.zone, view, ZONE_FIELDS);
      return;
    }
    const key = String(indexOf(id));
    const map = this.coll(kind);
    let obj: Entity;
    if (kind === "poles" || kind === "manholes") {
      const v = view.get(FIELDS[kind][0][1]) ?? 0;
      this.live.set(id, { obj: { v }, view, kind });
      map.set(key, v);
      this.fire(this.addCbs, kind, v, key);
      return;
    }
    obj = blank(FIELDS[kind]);
    obj[EID] = id;
    obj[KIND] = kind;
    this.fill(obj, view, FIELDS[kind]);
    this.live.set(id, { obj, view, kind });
    map.set(key, obj);
    this.fire(this.addCbs, kind, obj, key);
  }

  private removed(id: number) {
    const e = this.live.get(id);
    if (!e) return;
    this.live.delete(id);
    const key = String(indexOf(id));
    const map = this.coll(e.kind);
    const value = map.get(key);
    map.delete(key);
    this.fire(this.removeCbs, e.kind, value, key);
  }

  private fire(table: Map<string, Cb[]>, coll: string, value: unknown, key: string) {
    for (const fn of table.get(coll) ?? []) fn(value, key);
  }

  /** Read `fields` of `view` into `obj`; returns whether any changed. Listener callbacks are queued. */
  private fill(obj: Entity, view: any, fields: Field[]): boolean {
    const ls = this.listeners.get(obj);
    let changed = false;
    for (const [name, wire, conv] of fields) {
      const raw = view.get(wire);
      if (raw === undefined) continue;
      const v = convert(raw, conv);
      const prev = obj[name];
      if (v === prev) continue;
      obj[name] = v;
      changed = true;
      const fns = ls?.get(name);
      if (fns?.length) this.queued.push(fns, v, prev);
    }
    return changed;
  }

  private queued: any[] = [];
  private queueChange(kind: Kind, value: unknown, key: string) {
    const fns = this.changeCbs.get(kind);
    if (fns?.length) this.queued.push(fns, value, key);
  }

  /** One state patch: refresh every live entity, then the listeners, then the reconciler. */
  private patch() {
    const t0 = performance.now();
    const st = this.raw.stateTime as StateTime | undefined;
    if (st) this.clock.observe(st.serverTime);
    this.stats.patches++;
    for (const [id, e] of this.live) {
      if (e.kind === "poles" || e.kind === "manholes") {
        const v = e.view.get(FIELDS[e.kind][0][1]) ?? 0;
        if (v !== e.obj.v) {
          e.obj.v = v;
          const key = String(indexOf(id));
          this.coll(e.kind).set(key, v);
          this.queueChange(e.kind, v, key);
        }
        continue;
      }
      if (this.fill(e.obj, e.view, FIELDS[e.kind])) this.queueChange(e.kind, e.obj, String(indexOf(id)));
    }
    const r = this.raw.state.entity(ROUND_ID);
    if (r) { this.fill(this.state.round, r, ROUND_FIELDS); this.fill(this.state.round.zone, r, ZONE_FIELDS); }
    const g = this.raw.state.entity(GARBAGE_ID);
    if (g) this.fill(this.state.garbage, g, GARBAGE_FIELDS);
    this.stats.entities = this.live.size;

    const tick = st?.tick ?? 0;
    for (let i = this.acks.length - 1; i >= 0; i--) {
      if (this.acks[i].tick <= tick) { if (this.acks[i].number >= this.ack.number) this.ack = this.acks[i]; break; }
    }

    const q = this.queued;
    this.queued = [];
    for (let i = 0; i < q.length; i += 3) for (const fn of q[i] as Cb[]) fn(q[i + 1], q[i + 2]);
    this.stats.patchMs = this.stats.patchMs * 0.95 + (performance.now() - t0) * 0.05;
    for (const fn of this.afterState) fn();
  }

  /** The host answered commands up to `number` with the state of `tick` (cyg-web's `onCommandAck`). */
  private hookAcks() {
    this.raw.onCommandAck((number: number, tick: number) => {
      this.acks.push({ number, tick });
      if (this.acks.length > 256) this.acks.shift();
      this.ackCount++;
      for (const fn of this.afterAck) fn();
    });
  }
  /** Acks seen (tests). */
  ackCount = 0;

  private hookClock() {
    this.clock.bind(this.raw);
    // (the clock itself is cyg-web's: this ping only feeds the debug panel's smoothed round trip / jitter)
    const ping = () => this.raw.ping((ms: number) => this.clock.sample(typeof ms === "number" ? ms : 0));
    ping();
    this.pingTimer = setInterval(ping, 1000);
    (this.pingTimer as any).unref?.();
  }
  private stopPing() { if (this.pingTimer) clearInterval(this.pingTimer); this.pingTimer = null; }

  private hookLink() {
    this.raw.onDrop((code: number) => {
      this.link = "drop";
      this.stats.drops++;
      for (const fn of this.dropCbs) fn(code);
    });
    this.raw.onReconnect(() => {
      this.link = "ok";
      this.stats.reconnects++;
      // the server counts commands from the seat's last one, ours start over with the new link
      this.acks.length = 0;
      this.ack = { number: 0, tick: 0 };
      this.input.sentCount = 0;
      for (const fn of this.reconnectCbs) fn();
    });
    this.raw.onLeave((code: number) => {
      this.link = "left";
      this.stopPing();
      for (const fn of this.leaveCbs) fn(code);
    });
  }
}

function push(table: Map<string, Cb[]>, key: string, fn: Cb) {
  let l = table.get(key);
  if (!l) table.set(key, (l = []));
  l.push(fn);
}

function blank(fields: Field[]): Entity {
  const o: Entity = {};
  for (const [name, , conv] of fields) o[name] = conv === "b" ? false : conv === "s" || conv === "id" || conv === "drv" ? "" : 0;
  return o;
}

function newState(): GameState {
  const round = blank(ROUND_FIELDS) as unknown as Round;
  round.zone = blank(ZONE_FIELDS) as unknown as Round["zone"];
  return {
    players: new Map<string, Player>(), cars: new Map<string, Car>(), npcs: new Map<string, Npc>(), pickups: new Map<string, Pickup>(),
    bins: new Map<string, Bin>(), poles: new Map<string, number>(), manholes: new Map<string, number>(), grenades: new Map<string, Grenade>(),
    roster: new Map<string, PlayerInfo>(), round, garbage: blank(GARBAGE_FIELDS) as unknown as Garbage,
  };
}

export { eidOf };
