/**
 * The prediction layer over `NetRoom`: what the Colyseus SDK's `Predict` gave the game, rebuilt on
 * cyg-web.
 *
 *  - `value()` / `readAt()`: remote entities at the render time (`room.sample`, angle-aware, with
 *    `room.reckon` past the newest sample); our own player is the reconciler's.
 *  - `reconciler()`: our player stepped with the SAME Rust step the server runs (`trash_panda_predict.wasm`
 *    through `room.predictWasm`), once per sent `Cmd::Frame` (numbered commands); each state patch
 *    resets to the server's fields, replays the commands it hasn't acknowledged, and eases the
 *    visible difference away.
 *  - `defineEvent()`: optimistic events (hit markers, loot grabs, lamp posts, run-overs, throws)
 *    settled by a server message / state change, rejected once the server has gone past them.
 *  - `spawns()`: predicted stink bombs handed over to the server's grenade by input number.
 *
 * Plain TypeScript with no DOM; the step is the wasm the game hands in.
 */
import { INTERP_DELAY_MS, type InputHandle, type NetRoom } from "./CygNet.ts";
import type { GameState, PlayerInput } from "../shared/schema.ts";

type Key = string | number;

// ------------------------------------------------------------------------ events
export interface EventOptions<T> {
  label?: string;
  uniqueBy: (d: T) => Key;
  /** Ticks (commands) past the input after which a prediction nobody confirmed is rejected. */
  graceTicks?: number;
  onPredict?: (d: T) => void;
  onConfirm?: (d: T) => void;
  onReject?: (d: T) => void;
  /** The server did it though we never predicted it (`confirmOn` only). */
  onUnpredicted?: (key: Key) => void;
  /** Settle by state: an entry of `collection` whose `field` is `equals`. */
  confirmOn?: { collection: keyof GameState; field: string; equals: unknown };
}

export class EventChannel<T> {
  private readonly pending = new Map<Key, { data: T; tick: number }>();
  private readonly net: NetRoom;
  readonly opts: EventOptions<T>;
  constructor(net: NetRoom, opts: EventOptions<T>) {
    this.net = net;
    this.opts = opts;
    const c = opts.confirmOn;
    if (c) {
      net.cb.onAdd(c.collection, (obj: any, key: string) => {
        const settle = () => {
          const k = this.matchKey(key);
          if (this.pending.has(k)) this.confirm(k);
          else this.opts.onUnpredicted?.(k);
        };
        if (obj[c.field] === c.equals) { if (this.pending.has(this.matchKey(key))) this.confirm(this.matchKey(key)); return; }
        net.cb.listen(obj, c.field, (v: unknown) => { if (v === c.equals) settle(); });
      });
    }
  }
  /** Keys are strings in state collections but may be numbers in `uniqueBy` (`poles`). */
  private matchKey(key: string): Key {
    if (this.pending.has(key)) return key;
    const n = Number(key);
    return this.pending.has(n) ? n : key;
  }
  /** A live step predicted `data` at command `tick`. A key already waiting is ignored. */
  predict(data: T, tick: number) {
    const k = this.opts.uniqueBy(data);
    if (this.pending.has(k)) return;
    this.pending.set(k, { data, tick });
    this.opts.onPredict?.(data);
  }
  has(key: Key) { return this.pending.has(key) || this.pending.has(String(key)); }
  get size() { return this.pending.size; }
  /** The server said yes: how many predictions it settled (0 or 1). */
  confirm(key: Key): number {
    const k = this.pending.has(key) ? key : String(key);
    const p = this.pending.get(k);
    if (!p) return 0;
    this.pending.delete(k);
    this.opts.onConfirm?.(p.data);
    return 1;
  }
  reject(key: Key) {
    const p = this.pending.get(key);
    if (!p) return;
    this.pending.delete(key);
    this.opts.onReject?.(p.data);
  }
  /** Forget everything waiting (after a reconnect: input numbers start over). */
  clear() { this.pending.clear(); }
  /** The server has processed command `ack`: reject what it has gone past without settling. */
  settle(ack: number) {
    const grace = this.opts.graceTicks ?? 5;
    for (const [k, p] of [...this.pending]) if (ack >= p.tick + grace) this.reject(k);
  }
}

// ------------------------------------------------------------------------ spawns
export interface SpawnOptions<L, D> {
  owned: (server: any) => boolean;
  correlate: (local: L, server: any) => boolean;
  spawnTime?: (server: any) => number;
  step?: (local: L, dt: number) => void;
  fields: string[];
  /** Fixed sub-step of `step`, ms. */
  substep?: number;
  smoothMs?: number;
  /** How long a prediction waits for its server entity, ms. */
  ttl: () => number;
  onReject?: (local: L) => void;
  data: () => D;
}

export interface SpawnEntry<L, S, D> {
  id: number;
  /** "pending": predicted only; "confirmed": the server's now (ours); "remote": someone else's. */
  state: "pending" | "confirmed" | "remote";
  local: L | null;
  server: S | null;
  data: D;
  born: number;
  acc: number;
}
export interface SpawnHandle<L, D> { local: L; data: D; cancel(): void }

export class Spawns<S, L extends object, D> {
  private readonly list = new Map<number, SpawnEntry<L, S, D>>();
  private nextId = 1;
  private readonly net: NetRoom;
  private readonly opts: SpawnOptions<L, D>;
  constructor(net: NetRoom, collection: keyof GameState, opts: SpawnOptions<L, D>) {
    this.net = net;
    this.opts = opts;
    net.cb.onAdd(collection, (g: any) => this.serverAdded(g));
    net.cb.onRemove(collection, (g: any) => {
      for (const [id, e] of this.list) if (e.server === g) this.list.delete(id);
    });
  }
  get size() { return this.list.size; }
  entries() { return this.list.values(); }

  /** A predicted spawn: in the air until the server's entity with the matching input shows up. */
  spawn(local: L): SpawnHandle<L, D> {
    const id = this.nextId++;
    const entry: SpawnEntry<L, S, D> = { id, state: "pending", local, server: null, data: this.opts.data(), born: this.net.clock.now(), acc: 0 };
    this.list.set(id, entry);
    return { local, data: entry.data, cancel: () => { this.list.delete(id); } };
  }

  /** Where entry `e` is, `field` of it (the server's, reckoned to its present; else the predicted one). */
  value(e: SpawnEntry<L, S, D>, field: string): number {
    if (e.server) return this.net.reckonAt(e.server as object, field, this.net.clock.serverNow()) ?? (e.server as any)[field];
    return (e.local as any)?.[field] ?? 0;
  }

  private serverAdded(g: any) {
    if (this.opts.owned(g)) {
      for (const e of this.list.values()) {
        if (e.state === "pending" && e.local && this.opts.correlate(e.local, g)) { e.server = g; e.state = "confirmed"; return; }
      }
      this.add({ state: "confirmed", server: g });
      return;
    }
    this.add({ state: "remote", server: g });
  }
  private add(p: { state: SpawnEntry<L, S, D>["state"]; server: S }) {
    const id = this.nextId++;
    this.list.set(id, { id, state: p.state, local: null, server: p.server, data: this.opts.data(), born: this.net.clock.now(), acc: 0 });
  }

  /** Step the predicted ones (in the server's fixed sub-steps) and let the unclaimed expire. */
  tick(dtMs: number) {
    const now = this.net.clock.now();
    for (const [id, e] of this.list) {
      if (e.state !== "pending" || !e.local) continue;
      if (this.opts.step && this.opts.substep) {
        e.acc += dtMs;
        while (e.acc >= this.opts.substep) { this.opts.step(e.local, this.opts.substep / 1000); e.acc -= this.opts.substep; }
      }
      if (now - e.born > this.opts.ttl()) { this.list.delete(id); this.opts.onReject?.(e.local); }
    }
  }
  clearPending() { for (const [id, e] of this.list) if (e.state === "pending") this.list.delete(id); }
}

// ------------------------------------------------------------------------ reconciler
export interface StepInfo<S, I> {
  /** The command's number. */
  tick: number;
  /** The server time the input is read at (its arrival there). */
  reckonTime: number;
  cmd: I;
  /** The predicted raccoon before this frame's step and after it (`next` is the live state). */
  prev: S;
  next: S;
  /** Predict `data` on `channel` (the live step only: replays never come through here). */
  predict<T>(channel: EventChannel<T>, data: T): void;
}

/** Shortest signed arc, radians. */
function wrapPi(a: number): number {
  a = (a + Math.PI) % (2 * Math.PI);
  if (a < 0) a += 2 * Math.PI;
  return a - Math.PI;
}

export interface ReconcilerOptions<S, I> {
  input: InputHandle;
  /** `trash_panda_predict.wasm`: bytes, a compiled module, or a URL to fetch. */
  wasm: BufferSource | WebAssembly.Module | string;
  /** The wire id of our own player entity. */
  entityId: number;
  /** The game's names of the wasm's fields, in `cyg_fields` order (the wire's are `wireFields`). */
  fields: readonly (keyof S & string)[];
  wireFields: readonly string[];
  /** `fields`' per-field rules (angles). */
  rules?: Record<string, unknown>;
  /** The frozen world each command is stepped in (and replayed in, whatever has moved since). */
  world: (ctx: { seq: number; tick?: number; serverTime: number }) => object;
  /** Called once per live step (never for a replay): the game's reaction to what the step did. */
  onStep?: (info: StepInfo<S, I>) => void;
  /** How long the visible difference of a correction takes to ease away, ms. */
  smoothMs?: number;
  warnOnDivergence?: number;
}

/**
 * Our player predicted with the Rust step in WASM (`room.predictWasm`): each sent `Cmd::Frame` is
 * stepped at once; every state patch resets the prediction to the server's fields, replays the
 * commands it hasn't acknowledged (each in the world it was issued in), and the visible difference
 * is eased away here. `state` is the raw prediction (what the game's logic reads), `display(field)`
 * what is drawn.
 */
export class Reconciler<S extends object, I> {
  state: S;
  drift = { ema: 0, peak: 0 };
  lastCorrectionMag = 0;
  /** Visible offset (m) the display still owes the last correction. */
  readonly off = { x: 0, y: 0, z: 0 };
  /** Corrections applied (a server patch moved the prediction), for tests and the debug panel. */
  corrections = 0;
  private pred: any = null;
  private hooks: Array<() => void> = [];
  private disposed = false;
  private readonly net: NetRoom;
  private readonly self: S;
  private readonly opts: ReconcilerOptions<S, I>;
  private vals = new Float32Array(0);
  /** Sub-tick position (0..1) between `prevP` and `curP`, set once per frame by `Predict.tick`. */
  private alpha = 1;
  private prevP = { x: 0, y: 0, z: 0, yaw: 0 };
  private curP = { x: 0, y: 0, z: 0, yaw: 0 };
  private stepping = false;

  private constructor(net: NetRoom, self: S, opts: ReconcilerOptions<S, I>) {
    this.net = net;
    this.self = self;
    this.opts = opts;
    this.state = this.blank();
  }

  /** Load the wasm, bind it to our entity and route the input through it. */
  static async create<S extends object, I>(net: NetRoom, self: S, opts: ReconcilerOptions<S, I>): Promise<Reconciler<S, I>> {
    const r = new Reconciler<S, I>(net, self, opts);
    const fields = opts.rules ?? Object.fromEntries(opts.wireFields.map((f) => [f, true]));
    r.pred = await net.raw.predictWasm(opts.entityId, opts.wasm, {
      fields,
      world: (ctx: { seq: number; tick?: number; serverTime?: number }) =>
        // the server reads the input when it gets there: half a round trip on
        opts.world({ seq: ctx.seq, tick: ctx.tick, serverTime: (ctx.serverTime ?? net.clock.serverNow()) + net.clock.rtt() / 2 }),
    });
    opts.input.transport = (bytes, cmd) => r.command(bytes, cmd as unknown as I);
    r.hooks = [() => r.reconcile(), () => r.reconcile()];
    net.afterState.push(r.hooks[0]);
    net.afterAck.push(r.hooks[1]);
    net.onReconnect(() => { if (!r.disposed) r.reset(); });
    r.refresh();
    return r;
  }

  private blank(): S {
    const o: any = {};
    for (const f of this.opts.fields) o[f] = 0;
    return o as S;
  }

  /** The raw prediction into `state`; what a correction owes the display goes to `off`. Returns the correction (m). */
  private refresh(): number {
    // `view` rebuilds from the server's newest answer first. With the correction still in it (kept
    // while no time passes) minus the bare prediction (everything faded at once) it is the owed part.
    const shown: Float32Array = this.pred.view(0, 1);
    const raw: Float32Array = this.pred.view(1e6, 1);
    if (raw.length === 0) return 0;
    const fs = this.opts.fields;
    const s: any = this.state;
    const dx = shown[0] - raw[0], dy = shown[1] - raw[1], dz = shown[2] - raw[2];
    const o = { ...this.curP };
    for (let i = 0; i < fs.length; i++) s[fs[i]] = fs[i] === "grounded" ? raw[i] !== 0 : raw[i];
    this.readPose(this.curP);
    // a rebuild (not a step) moves the whole prediction: carry the previous sample with it so the lerp stays smooth
    if (!this.stepping) {
      this.prevP.x += this.curP.x - o.x; this.prevP.y += this.curP.y - o.y; this.prevP.z += this.curP.z - o.z;
      this.prevP.yaw += wrapPi(this.curP.yaw - o.yaw);
    }
    const mag = Math.hypot(dx, dy, dz);
    if (mag === 0) return 0;
    // what the screen shows must not jump: owe the difference and ease it away (a teleport-sized one just snaps)
    if (mag < 4) { this.off.x += dx; this.off.y += dy; this.off.z += dz; }
    else this.off.x = this.off.y = this.off.z = 0;
    return mag;
  }

  /** A state patch landed: the prediction was rebuilt on the server's player. */
  private reconcile() {
    const mag = this.refresh();
    if (mag > 0) this.corrections++;
    this.lastCorrectionMag = mag;
    const d = this.net.raw.driftMetrics?.();
    if (d) { this.drift.ema = d.ema ?? this.drift.ema; this.drift.peak = d.peak ?? this.drift.peak; }
    if (this.opts.warnOnDivergence && mag > this.opts.warnOnDivergence) console.warn(`reconcile drift ${mag.toFixed(2)} m`);
  }

  /** `Cmd::Frame` bytes out: send and step it at once. Returns its number (`undefined`: the link is down). */
  private command(bytes: Uint8Array, cmd: I): number | undefined {
    // (settle any pending rebuild first, so the step's own effect is all that differs)
    this.refresh();
    const prev = this.copy();
    const before = { ...this.curP };
    const n: number | undefined = this.pred.command(bytes);
    if (n === undefined) return undefined;
    this.stepping = true;
    try { this.refresh(); } finally { this.stepping = false; }
    this.prevP = before;
    const reckonTime = this.net.clock.serverNow() + this.net.clock.rtt() / 2;
    this.opts.onStep?.({
      tick: n, reckonTime, cmd, prev, next: this.state,
      predict: <T>(channel: EventChannel<T>, data: T) => channel.predict(data, n),
    });
    return n;
  }

  private copy(): S { return { ...(this.state as object) } as S; }

  /** Stop predicting: unhook from the room and give the input back to the plain command path. */
  dispose() {
    this.disposed = true;
    const drop = (list: Array<() => void>, fn: () => void) => { const i = list.indexOf(fn); if (i >= 0) list.splice(i, 1); };
    drop(this.net.afterState, this.hooks[0]);
    drop(this.net.afterAck, this.hooks[1]);
    this.opts.input.transport = null;
  }

  /** A server-side teleport (respawn, round start): predict from there, don't glide. */
  reset() {
    this.off.x = this.off.y = this.off.z = 0;
    this.lastCorrectionMag = 0;
    this.refresh();
    this.off.x = this.off.y = this.off.z = 0;
    this.prevP = { ...this.curP };
  }

  private readPose(out: { x: number; y: number; z: number; yaw: number }) {
    const s: any = this.state;
    out.x = s.x ?? 0; out.y = s.y ?? 0; out.z = s.z ?? 0; out.yaw = s.yaw ?? 0;
  }

  /** Fraction of a simulation step elapsed since the last one (`acc / step`). */
  setAlpha(a: number) { this.alpha = a < 0 ? 0 : a > 1 ? 1 : a; }

  /** Ease the owed offset away (once per frame). */
  decay(dtMs: number) {
    const k = Math.exp(-dtMs / (this.opts.smoothMs ?? 60));
    this.off.x *= k; this.off.y *= k; this.off.z *= k;
  }

  /** The drawn value of `field`: the predicted state, plus what a correction still owes. */
  display(field: string): number {
    const v = (this.state as any)[field] as number;
    const a = this.alpha, p = this.prevP, c = this.curP;
    // sub-tick: draw between the last two predicted steps (not across a teleport-sized jump)
    if (a < 1 && Math.hypot(c.x - p.x, c.y - p.y, c.z - p.z) < 4) {
      if (field === "x") return p.x + (c.x - p.x) * a + this.off.x;
      if (field === "y") return p.y + (c.y - p.y) * a + this.off.y;
      if (field === "z") return p.z + (c.z - p.z) * a + this.off.z;
    }
    if (field === "yaw" && a < 1) return p.yaw + wrapPi(c.yaw - p.yaw) * a;
    return field === "x" ? v + this.off.x : field === "y" ? v + this.off.y : field === "z" ? v + this.off.z : v;
  }

  /** Commands the server hasn't acknowledged yet. */
  get pendingCount() { return this.net.raw.pendingCommands.length; }
  /** Commands still holding their frozen world. */
  get pendingWorlds(): number { return this.pred.pendingWorlds; }
  /** The wasm prediction handle (tests). */
  get prediction() { return this.pred; }
}

// ------------------------------------------------------------------------ Predict
export interface PredictOptions { name?: string; delay?: number }

export class Predict {
  private readonly events: EventChannel<any>[] = [];
  private readonly spawnLists: Spawns<any, any, any>[] = [];
  private recon: Reconciler<any, any> | null = null;
  private last = 0;
  private acc = 0;
  private readonly delay: number;

  readonly net: NetRoom;
  constructor(net: NetRoom, opts: PredictOptions = {}) {
    this.net = net;
    this.delay = opts.delay ?? INTERP_DELAY_MS;
    net.afterState.push(() => { for (const c of this.events) c.settle(net.ack.number); });
    net.onReconnect(() => { for (const c of this.events) c.clear(); for (const s of this.spawnLists) s.clearPending(); });
  }

  /** `entity.field` as drawn: the reconciler's for our own player, else sampled at the render time. */
  value(entity: any, field: string): number {
    if (this.recon && entity === (this.recon as any).selfRef) return this.recon.display(field);
    const v = this.net.sampleAt(entity, field);
    return v === undefined ? entity[field] : v;
  }

  /** Pose of `entity` at server time `time`: sampled inside its history, dead-reckoned past it. */
  readAt<O extends Record<string, number>>(entity: any, fields: readonly string[], time: number, out: O): O {
    for (const f of fields) (out as any)[f] = this.net.reckonAt(entity, f, time) ?? entity[f];
    return out;
  }

  /**
   * Fixed steps due at frame time `now` (ms): one `Cmd::Frame` per simulation step, however the
   * frames fall. Also advances the eased corrections and the predicted spawns.
   */
  tick(now: number): number {
    const step = 1000 / this.net.tickRate;
    if (!this.last) { this.last = now; return 0; }
    const dt = Math.min(250, now - this.last);
    this.last = now;
    this.acc += dt;
    let n = Math.floor(this.acc / step);
    if (n > 5) { n = 5; this.acc = 0; } else this.acc -= n * step;
    this.recon?.decay(dt);
    this.recon?.setAlpha(this.acc / step);
    for (const s of this.spawnLists) s.tick(dt);
    return n;
  }

  defineEvent<T>(opts: EventOptions<T>): EventChannel<T> {
    const c = new EventChannel<T>(this.net, opts);
    this.events.push(c);
    return c;
  }

  spawns<_K extends string, L extends object, D>(collection: keyof GameState, opts: SpawnOptions<L, D>): Spawns<any, L, D> {
    const s = new Spawns<any, L, D>(this.net, collection, opts);
    this.spawnLists.push(s);
    return s;
  }

  async reconciler<S extends object, I = PlayerInput>(self: S, opts: ReconcilerOptions<S, I>): Promise<Reconciler<S, I>> {
    const r = await Reconciler.create<S, I>(this.net, self, opts);
    (r as any).selfRef = self;
    this.recon = r;
    return r;
  }
}

export type { InputHandle };
