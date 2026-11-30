/**
 * `trash_panda_predict.wasm`: the Rust player step (`trash-panda-sim`'s `step_player`, the very code
 * the server room runs) compiled for the browser, plus what the client needs around it.
 *
 *  - the wasm is handed to `room.predictWasm(entity, wasm, { world })`, which numbers each frame,
 *    steps the prediction with it, and on every server patch resets to the server's fields and
 *    replays the commands it hasn't acknowledged (with the world each was issued in);
 *  - `RaccoonStepper` runs the same exports directly, for bodies that aren't ours (a remote raccoon
 *    a train is about to hit) and for tests;
 *  - `WorldSnapshot` is the frozen world a step reads (`trash-panda-sim`'s `predict::World`).
 *
 * Plain TypeScript, no DOM: Node runs it as is.
 */

/** The 27 predicted fields, in the order `cyg_fields` lists them (Rust `Raccoon`); the wire names. */
export const PREDICT_FIELDS = [
  "x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh", "lx", "ly", "lz", "lyaw", "steer", "yaw_rate",
  "grounded", "weapon", "ammo1", "ammo2", "ammo3", "ammo4", "cd", "timer", "zoomies", "charge", "coyote", "stench",
] as const;

/** The game's names for the same fields (`schema.ts` `SIM_FIELDS`). */
export const PREDICT_GAME_FIELDS = [
  "x", "y", "z", "vx", "vy", "vz", "yaw", "mode", "veh", "lx", "ly", "lz", "lyaw", "steer", "yawRate",
  "grounded", "weapon", "ammo1", "ammo2", "ammo3", "ammo4", "cd", "timer", "zoomies", "charge", "coyote", "stench",
] as const;

/** Per-field rules `room.predictWasm` reconciles with: facings take the short way round. */
export const PREDICT_RULES: Record<string, true | { angle: "radians" }> = Object.fromEntries(
  PREDICT_FIELDS.map((f) => [f, f === "yaw" || f === "lyaw" ? { angle: "radians" as const } : true]),
);

/** A car as the step reads it (`WorldCar`). `flags`: bit 0 driven, bit 1 wreck. */
export interface WorldCar { id: number; kind: number; flags: number; x: number; z: number; yaw: number; vx: number; vz: number; half_w: number; half_l: number; roof: number }
/** Loot (`WorldPickup`). `flags`: bit 0 carried. */
export interface WorldPickup { id: number; kind: number; flags: number; x: number; y: number; z: number }
/** What the step reads that isn't the static town or a train (`predict::World`). */
export interface WorldSnapshot {
  server_time: number;
  hp_full: number;
  flooded: number;
  cars: WorldCar[];
  pickups: WorldPickup[];
  blocked_bins: number[];
  poles_down: number[];
  open_manholes: number[];
}
export const EMPTY_WORLD: Readonly<WorldSnapshot> = Object.freeze({
  server_time: 0, hp_full: 0, flooded: 0, cars: [], pickups: [], blocked_bins: [], poles_down: [], open_manholes: [],
});

/** Wire layout of `WorldSnapshot` (the module's `cyg_world_schema`), little-endian. */
export function encodeWorld(w: WorldSnapshot): Uint8Array {
  const size = 8 + 1 + 1 + 2 + w.cars.length * 38 + 2 + w.pickups.length * 18 + 2 + w.blocked_bins.length * 2 + 2 + w.poles_down.length * 2 + 2 + w.open_manholes.length * 2;
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  let o = 0;
  v.setFloat64(o, w.server_time, true); o += 8;
  v.setUint8(o++, w.hp_full); v.setUint8(o++, w.flooded);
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
  return new Uint8Array(buf);
}

/** Compile `bytes` (or pass a module through) so it can be instantiated more than once. */
export async function compilePredict(src: BufferSource | WebAssembly.Module): Promise<WebAssembly.Module> {
  return src instanceof WebAssembly.Module ? src : WebAssembly.compile(src);
}

/**
 * The step exports driven by hand: `step(vals, cmd, world)` runs one `Cmd::Frame` on 27 field
 * values, the way `room.predictWasm` does for our own raccoon.
 */
export class RaccoonStepper {
  private readonly ex: any;
  private constructor(instance: WebAssembly.Instance) { this.ex = instance.exports; }
  static async create(src: BufferSource | WebAssembly.Module): Promise<RaccoonStepper> {
    const module = await compilePredict(src);
    return new RaccoonStepper(await WebAssembly.instantiate(module, {}));
  }
  /** The field list the module exports (`cyg_fields`), to check it still matches `PREDICT_FIELDS`. */
  fields(): string[] {
    const ptr = this.ex.cyg_fields_ptr() >>> 0, len = this.ex.cyg_fields_len() >>> 0;
    return JSON.parse(new TextDecoder().decode(new Uint8Array(this.ex.memory.buffer, ptr, len)));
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
