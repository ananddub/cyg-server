/**
 * The prediction layer over `NetRoom`: what the Colyseus SDK's `Predict` gave the game, rebuilt on
 * cyg-web.
 *
 *  - `value()` / `readAt()`: remote entities at the render time (`room.sample`, angle-aware, with
 *    `room.reckon` past the newest sample); our own player is the reconciler's.
 *  - `reconciler()`: our player stepped with the SAME Rust step the server runs (`game.predict.wasm`
 *    through `room.predictWasm`), once per sent `Cmd::Frame` (numbered commands); each state patch
 *    resets to the server's fields, replays the commands it hasn't acknowledged, and eases the
 *    visible difference away.
 *  - `defineEvent()`: optimistic events (hit markers, loot grabs, lamp posts, run-overs, throws)
 *    settled by a server message / state change, rejected once the server has gone past them.
 *  - `spawns()`: predicted stink bombs handed over to the server's grenade by input number.
 *
 * Plain TypeScript with no DOM; the step is the wasm the game hands in.
 */
import { smoothStamp } from "../shared/train.js";
import { PoseSmoother, OFFSET_MS, type NumKeys, type PoseSmootherOptions } from "../../../../../sdk/client/web/smooth.js";
import { camel } from "./PredictWasm.ts";
import { INTERP_DELAY_MS, type InputHandle, type NetRoom } from "./CygNet.ts";
import type { GameState, PlayerInput } from "../shared/schema.ts";
import type { Kind } from "./cyg.gen.ts";

export type { NumKeys };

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
  confirmOn?: { collection: Kind; field: string; equals: unknown };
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

export class Spawns<S extends object, L extends object, D> {
  private readonly list = new Map<number, SpawnEntry<L, S, D>>();
  private nextId = 1;
  private readonly net: NetRoom;
  private readonly opts: SpawnOptions<L, D>;
  constructor(net: NetRoom, collection: Kind, opts: SpawnOptions<L, D>) {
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
  value(e: SpawnEntry<L, S, D>, field: NumKeys<S>): number {
    if (e.server) return this.net.reckonAt(e.server as object & S, field, this.net.clock.serverNow()) ?? (e.server as any)[field];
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

export interface ReconcilerOptions<S, I> {
  input: InputHandle;
  /** `game.predict.wasm`: bytes, a compiled module, or a URL to fetch. */
  wasm: BufferSource | WebAssembly.Module | string;
  /** The wire id of our own player entity. */
  entityId: number;
  /**
   * The game's names of the wasm's fields, in `cyg_fields` order. Omitted: the module's own names
   * (`#[derive(PredictState)]`), camelCased (`yaw_rate` -> `yawRate`); its `#[predict(angle)]`
   * fields reconcile the short way round with no rules listed here.
   */
  fields?: readonly (keyof S & string)[];
  /** The wire names of `fields` (needs `fields`), and `rules` their per-field rules: both normally read from the module. */
  wireFields?: readonly string[];
  rules?: Record<string, unknown>;
  /** The frozen world each command is stepped in (and replayed in, whatever has moved since). */
  world: (ctx: { seq: number; tick?: number; serverTime: number }) => object;
  /** Called once per live step (never for a replay): the game's reaction to what the step did. */
  onStep?: (info: StepInfo<S, I>) => void;
  /** How long the visible difference of a correction takes to ease away, ms. */
  smoothMs?: number;
  /** The drawn pose: which channels are smoothed, which are facings, what snaps the follower (see `PoseSmoother`). */
  pose?: Partial<PoseSmootherOptions<NumKeys<S>>>;
  /** `false`: draw the plain extrapolated prediction, no follower. */
  smooth?: boolean;
  warnOnDivergence?: number;
}

/** (the channel names are checked against the entity where the reconciler is created: `NumKeys<S>`) */
const DEFAULT_POSE: PoseSmootherOptions<any> = { channels: ["x", "y", "z", "yaw"], angles: ["yaw"] };

/**
 * Our player predicted with the Rust step in WASM (`room.predictWasm`): each sent `Cmd::Frame` is
 * stepped at once; every state patch resets the prediction to the server's fields, replays the
 * commands it hasn't acknowledged (each in the world it was issued in), and the visible difference
 * is eased away by the `PoseSmoother`. `state` is the raw prediction (what the game's logic reads),
 * `display(field)` what is drawn.
 */
export class Reconciler<S extends object, I> {
  state: S;
  drift = { ema: 0, peak: 0 };
  lastCorrectionMag = 0;
  /** Corrections applied (a server patch moved the prediction), for tests and the debug panel. */
  corrections = 0;
  private pred: any = null;
  /** The last input's smoothed reckon stamp (see `smoothStamp`). */
  lastStamp: number | null = null;
  private hooks: Array<() => void> = [];
  private disposed = false;
  private readonly net: NetRoom;
  private readonly self: S;
  private readonly opts: ReconcilerOptions<S, I>;
  /** The drawn pose: prev/cur samples, owed offset and the follower. */
  readonly pose: PoseSmoother<NumKeys<S>>;
  /** The game's field names in slot order, and where the position channels sit in them. */
  private names: string[] = [];
  private posIdx: number[] = [];
  private stepping = false;

  private constructor(net: NetRoom, self: S, opts: ReconcilerOptions<S, I>) {
    this.net = net;
    this.self = self;
    this.opts = opts;
    this.pose = new PoseSmoother<NumKeys<S>>({
      ...DEFAULT_POSE,
      ...opts.pose,
      offsetMs: opts.smoothMs ?? OFFSET_MS,
      smooth: opts.smooth ?? true,
    });
    this.state = {} as S;
  }

  /** Visible offset (m) the display still owes the last correction. */
  get off() { return this.pose.off as { x: number; y: number; z: number }; }

  /** Load the wasm, bind it to our entity and route the input through it. */
  static async create<S extends object, I>(net: NetRoom, self: S, opts: ReconcilerOptions<S, I>): Promise<Reconciler<S, I>> {
    const r = new Reconciler<S, I>(net, self, opts);
    const explicit = opts.rules ?? (opts.wireFields ? Object.fromEntries(opts.wireFields.map((f) => [f, true])) : undefined);
    r.pred = await net.raw.predictWasm(opts.entityId, opts.wasm, {
      ...(explicit ? { fields: explicit } : {}),
      world: (ctx: { seq: number; tick?: number; serverTime?: number }) => {
        // the server reads the input when it gets there: half a round trip on, and (as the server
        // does) even one tick per input, so the trains stand where it will put them
        const measured = (ctx.serverTime ?? net.clock.serverNow()) + net.clock.rtt() / 2;
        r.lastStamp = smoothStamp(r.lastStamp, measured, net.tickRate);
        return opts.world({ seq: ctx.seq, tick: ctx.tick, serverTime: r.lastStamp });
      },
    });
    r.names = [...(opts.fields ?? (r.pred.fields as string[]).map(camel))];
    r.posIdx = r.pose.position.map((k) => r.names.indexOf(k));
    if (r.posIdx.some((i) => i < 0)) throw new Error(`predicted fields ${r.names.join(",")} lack a position channel of ${r.pose.position.join(",")}`);
    r.state = r.blank();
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
    for (const f of this.names) o[f] = 0;
    return o as S;
  }

  /** The raw prediction into `state`; what a correction owes the display goes to the pose. Returns the correction (m). */
  private refresh(): number {
    // `view` rebuilds from the server's newest answer first. With the correction still in it (kept
    // while no time passes) minus the bare prediction (everything faded at once) it is the owed part.
    const shown: Float32Array = this.pred.view(0, 1);
    const raw: Float32Array = this.pred.view(1e6, 1);
    if (raw.length === 0) return 0;
    const s: any = this.state;
    const delta = this.posIdx.map((i) => shown[i] - raw[i]);
    for (let i = 0; i < this.names.length; i++) s[this.names[i]] = this.names[i] === "grounded" ? raw[i] !== 0 : raw[i];
    // a rebuild (not a step) moves the whole prediction: the pose carries its previous sample with it
    this.pose.rebuild(s, this.stepping);
    // what the screen shows must not jump: owe the difference and ease it away (a teleport-sized one just snaps)
    return this.pose.owe(delta);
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
    const before = { ...this.pose.cur };
    const n: number | undefined = this.pred.command(bytes);
    if (n === undefined) return undefined;
    this.stepping = true;
    try { this.refresh(); } finally { this.stepping = false; }
    this.pose.commit(before);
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
    this.pose.clearOwed();
    this.lastCorrectionMag = 0;
    this.refresh();
    this.pose.snap();
  }

  /** Fraction of a simulation step elapsed since the last one (`acc / step`). */
  setAlpha(a: number) { this.pose.setAlpha(a); }

  /** Ease the owed offset away (once per frame). */
  decay(dtMs: number) { this.pose.decay(dtMs); }

  /**
   * The drawn value of `field`, plus what a correction still owes. The target is the raw prediction
   * carried on by the elapsed part of a step, chased by one critically-damped follower
   * (`FOLLOW_MS`); y never goes under the raw floor, facings take the short way across the seam, a
   * mode/veh change or a teleport-sized step snaps. See `PoseSmoother`.
   */
  display(field: NumKeys<S>): number {
    return this.pose.display(field, this.state[field] as number);
  }

  /**
   * The whole drawn pose of `fields` into `out` in one pass (one follower advance, no per-field
   * lookups): `out[f] === display(f)`. Reuse `out` across frames to allocate nothing.
   */
  displayPose<O extends Partial<Record<NumKeys<S>, number>>>(fields: readonly NumKeys<S>[], out: O): O {
    return this.pose.pose(this.state, out, fields) as O;
  }

  /** Commands the server hasn't acknowledged yet. */
  get pendingCount() { return this.net.raw.pendingCommands.length; }
  /** Commands still holding their frozen world. */
  get pendingWorlds(): number { return this.pred.pendingWorlds; }
  /** The wasm prediction handle (tests). */
  get prediction() { return this.pred; }
}

// ------------------------------------------------------------------------ Predict
export interface PredictOptions {
  name?: string;
  delay?: number;
  /**
   * Ease remote poses with the output springs (`SMOOTH_MS`) when drawing them (default). `false` is the
   * plain interpolation the server's lag-compensation rewind reconstructs: what the shared step must
   * collide against (the original's second `phys` Predict without `smoothMs`).
   */
  smooth?: boolean;
}

export class Predict {
  private readonly events: EventChannel<any>[] = [];
  private readonly spawnLists: Spawns<any, any, any>[] = [];
  private recon: Reconciler<any, any> | null = null;
  private last = 0;
  private acc = 0;
  private readonly delay: number;
  private readonly smooth: boolean;
  /** The render time of the frame being drawn: every read of one frame sees the same instant. */
  private frameTime: number | undefined;

  readonly net: NetRoom;
  constructor(net: NetRoom, opts: PredictOptions = {}) {
    this.net = net;
    this.delay = opts.delay ?? INTERP_DELAY_MS;
    this.smooth = opts.smooth ?? true;
    net.afterState.push(() => { for (const c of this.events) c.settle(net.ack.number); });
    net.onReconnect(() => { for (const c of this.events) c.clear(); for (const s of this.spawnLists) s.clearPending(); });
  }

  /** `entity.field` as drawn: the reconciler's for our own player, else sampled at the render time. */
  value<E extends object>(entity: E, field: NumKeys<E>): number {
    if (this.recon && entity === (this.recon as any).selfRef) return this.recon.display(field as never);
    const v = this.net.sampleAt(entity, field, this.frameTime, this.smooth);
    return v === undefined ? (entity as any)[field] : v;
  }

  /**
   * `fields` of `entity` as drawn, into `out`: the whole pose in one call (`value()` for each field, with
   * our own player's read in one pass off the reconciler). Reuse `out` per frame to allocate nothing.
   */
  pose<E extends object, O extends Partial<Record<NumKeys<E>, number>>>(entity: E, fields: readonly NumKeys<E>[], out: O): O {
    if (this.recon && entity === (this.recon as any).selfRef) return this.recon.displayPose(fields as never, out as never) as O;
    const time = this.frameTime, smooth = this.smooth;
    for (let i = 0; i < fields.length; i++) {
      const f = fields[i];
      const v = this.net.sampleAt(entity, f, time, smooth);
      (out as any)[f] = v === undefined ? entity[f] : v;
    }
    return out;
  }

  /** Fix the render time (server ms) every `value()` of this frame samples at; `undefined` reads the clock per call. */
  setFrameTime(t: number | undefined) { this.frameTime = t; }

  /** Pose of `entity` at server time `time`: sampled inside its history, dead-reckoned past it. */
  readAt<E extends object, O extends Partial<Record<NumKeys<E>, number>>>(entity: E, fields: readonly NumKeys<E>[], time: number, out: O): O {
    for (const f of fields) (out as any)[f] = this.net.reckonAt(entity, f, time) ?? (entity as any)[f];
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

  spawns<K extends Kind, L extends object, D>(collection: K, opts: SpawnOptions<L, D>): Spawns<Extract<GameState[K] extends Map<string, infer V> ? V : never, object>, L, D> {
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
