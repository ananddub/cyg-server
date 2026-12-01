/**
 * `game.predict.wasm`: the Rust player step (`trash-panda` (src/sim)'s `step_player`, the very code
 * the server room runs) compiled for the browser, plus what the client needs around it.
 *
 *  - the wasm is handed to `room.predictWasm(entity, wasm, { world })`, which numbers each frame,
 *    steps the prediction with it, and on every server patch resets to the server's fields and
 *    replays the commands it hasn't acknowledged (with the world each was issued in);
 *  - `RaccoonStepper` runs the same exports directly, for bodies that aren't ours (a remote raccoon
 *    a train is about to hit) and for tests; it packs / unpacks a player by the module's own field list;
 *  - `WorldSnapshot` is the frozen world a step reads (`trash-panda` (src/sim)'s `predict::World`).
 *
 * Plain TypeScript, no DOM: Node runs it as is.
 */

// The predicted fields are not listed here: `game.predict.wasm` names them (`cyg_fields`, the Rust
// `PlayerMotion` fields) and its facings (`cyg_angles`, `#[predict(angle)]`), `room.predictWasm` reads
// both, and `RaccoonStepper` maps them to the game's camelCase (`yaw_rate` -> `yawRate`).

/** A car as the step reads it (`WorldCar`). `flags`: bit 0 driven, bit 1 wreck. */
export interface WorldCar { id: number; kind: number; flags: number; x: number; z: number; yaw: number; vx: number; vz: number; half_w: number; half_l: number; roof: number }
/** Loot (`WorldPickup`). `flags`: bit 0 carried. */
export interface WorldPickup { id: number; kind: number; flags: number; x: number; y: number; z: number }
/** A townsperson a car can hit (`WorldNpc`): their `npcs` key and where the input's time has them. */
export interface WorldNpc { key: number; x: number; y: number; z: number }
/** What the step reads that isn't the static town or a train (`predict::World`). */
export interface WorldSnapshot {
  server_time: number;
  hp_full: number;
  flooded: number;
  /** 1 while the round is frozen before GO (`round_frozen` of the command's arrival time). */
  frozen: number;
  cars: WorldCar[];
  pickups: WorldPickup[];
  blocked_bins: number[];
  poles_down: number[];
  open_manholes: number[];
  npcs: WorldNpc[];
}
export const EMPTY_WORLD: Readonly<WorldSnapshot> = Object.freeze({
  server_time: 0, hp_full: 0, flooded: 0, frozen: 0, cars: [], pickups: [], blocked_bins: [], poles_down: [], open_manholes: [], npcs: [],
});

/** Wire layout of `WorldSnapshot` (the module's `cyg_world_schema`), little-endian. */
export function encodeWorld(w: WorldSnapshot): Uint8Array {
  const size = 8 + 1 + 1 + 1 + 2 + w.cars.length * 38 + 2 + w.pickups.length * 18 + 2 + w.blocked_bins.length * 2 + 2 + w.poles_down.length * 2 + 2 + w.open_manholes.length * 2 + 2 + w.npcs.length * 16;
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  let o = 0;
  v.setFloat64(o, w.server_time, true); o += 8;
  v.setUint8(o++, w.hp_full); v.setUint8(o++, w.flooded); v.setUint8(o++, w.frozen);
  v.setUint16(o, w.cars.length, true); o += 2;
  for (const c of w.cars) {
    v.setInt32(o, c.id, true); o += 4;
    v.setUint8(o++, c.kind); v.setUint8(o++, c.flags);
    for (const f of [c.x, c.z, c.yaw, c.vx, c.vz, c.half_w, c.half_l, c.roof]) { v.setFloat32(o, f, true); o += 4; }
  }
  v.setUint16(o, w.pickups.length, true); o += 2;
  for (const p of w.pickups) {
    v.setUint32(o, p.id, true); o += 4;
    v.setUint8(o++, p.kind); v.setUint8(o++, p.flags);
    for (const f of [p.x, p.y, p.z]) { v.setFloat32(o, f, true); o += 4; }
  }
  for (const list of [w.blocked_bins, w.poles_down, w.open_manholes]) {
    v.setUint16(o, list.length, true); o += 2;
    for (const i of list) { v.setUint16(o, i, true); o += 2; }
  }
  v.setUint16(o, w.npcs.length, true); o += 2;
  for (const n of w.npcs) {
    v.setUint32(o, n.key, true); o += 4;
    for (const f of [n.x, n.y, n.z]) { v.setFloat32(o, f, true); o += 4; }
  }
  return new Uint8Array(buf);
}

/** What one predicted step set off beyond the predicted fields (`sim::predict::events_bytes`). */
export interface StepOutcome {
  /** Lamp posts the car knocked over: the post's index and the way it falls. */
  knocked: Array<{ i: number; fall: number }>;
  /** Townsfolk it ran over: their key, where they were and their launch; `at`: when in the step (0..1). */
  runOver: Array<{ key: number; x: number; y: number; z: number; vx: number; vy: number; vz: number; at: number }>;
}

/** `yaw_rate` -> `yawRate`. */
export const camel = (wire: string) => wire.replace(/_([a-z0-9])/g, (_, c: string) => c.toUpperCase());

/** Compile `bytes` (or pass a module through) so it can be instantiated more than once. */
export async function compilePredict(src: BufferSource | WebAssembly.Module): Promise<WebAssembly.Module> {
  return src instanceof WebAssembly.Module ? src : WebAssembly.compile(src);
}

/**
 * The step exports driven by hand: `step(vals, cmd, world)` runs one `Cmd::Frame` on the module's field
 * values, the way `room.predictWasm` does for our own raccoon.
 */
export class RaccoonStepper {
  private readonly ex: any;
  /** The game's (camelCase) names of the module's fields, in slot order. */
  readonly names: readonly string[];
  private constructor(instance: WebAssembly.Instance) {
    this.ex = instance.exports;
    this.names = this.fields().map(camel);
  }
  static async create(src: BufferSource | WebAssembly.Module): Promise<RaccoonStepper> {
    const module = await compilePredict(src);
    return new RaccoonStepper(await WebAssembly.instantiate(module, {}));
  }
  /** The field list the module exports (`cyg_fields`): the wire names, in slot order. */
  fields(): string[] { return this.list("cyg_fields"); }
  /** The module's facings in radians (`cyg_angles`, from `#[predict(angle)]`). */
  angles(): string[] { return this.list("cyg_angles"); }
  private list(name: string): string[] {
    const ptr = this.ex[`${name}_ptr`]() >>> 0, len = this.ex[`${name}_len`]() >>> 0;
    return JSON.parse(new TextDecoder().decode(new Uint8Array(this.ex.memory.buffer, ptr, len)));
  }
  /** `state`'s named fields as the module's slots (booleans are 0 / 1). */
  pack(state: object): Float32Array {
    const f: any = state;
    return Float32Array.from(this.names, (k) => (f[k] === true ? 1 : f[k] === false ? 0 : Number(f[k])));
  }
  /** Write the module's slots back into `state` (`grounded`-style booleans stay booleans). */
  unpack(vals: Float32Array, state: object): void {
    const f: any = state;
    this.names.forEach((k, i) => { f[k] = typeof f[k] === "boolean" ? vals[i] !== 0 : vals[i]; });
  }
  /**
   * The step `prev` (named fields) takes under `cmd` in `world`, and what it set off: the one-way events
   * (a post knocked over, a person run over) the fields can't carry. The game keeps them to leave those
   * out of the next frozen world, as the server does once they are gone.
   */
  outcome(prev: object, cmd: Uint8Array, world: WorldSnapshot): StepOutcome {
    const vals = this.pack(prev);
    this.step(vals, cmd, encodeWorld(world));
    const ptr = this.ex.cyg_predict_events_ptr() >>> 0, len = this.ex.cyg_predict_events_len() >>> 0;
    const v = new DataView(this.ex.memory.buffer, ptr, len);
    const out: StepOutcome = { knocked: [], runOver: [] };
    let o = 0;
    for (let n = v.getUint8(o++); n > 0; n--) { out.knocked.push({ i: v.getUint16(o, true), fall: v.getInt32(o + 2, true) }); o += 6; }
    for (let n = v.getUint8(o++); n > 0; n--) {
      const f = (k: number) => v.getFloat32(o + 4 + k * 4, true);
      out.runOver.push({ key: v.getUint32(o, true), x: f(0), y: f(1), z: f(2), vx: f(3), vy: f(4), vz: f(5), at: f(6) });
      o += 32;
    }
    return out;
  }
  /** One step of `vals` (in place) with command bytes `cmd` in `world` (encoded). */
  step(vals: Float32Array, cmd: Uint8Array, world: Uint8Array, entity = 0) {
    const vp = this.ex.cyg_vals_buf(vals.length) >>> 0;
    const cp = this.ex.cyg_cmd_buf(cmd.length) >>> 0;
    const wp = this.ex.cyg_world_buf(world.length) >>> 0;
    // (the buffers may have grown the memory: take its view after allocating all three)
    const mem = this.ex.memory.buffer;
    new Float32Array(mem, vp, vals.length).set(vals);
    new Uint8Array(mem, cp, cmd.length).set(cmd);
    new Uint8Array(mem, wp, world.length).set(world);
    this.ex.cyg_predict_step_world(vals.length, cmd.length, world.length, entity);
    vals.set(new Float32Array(this.ex.memory.buffer, vp, vals.length));
  }
}
