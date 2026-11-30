// CYG Browser / Web Client SDK backed by shared `cyg_client.wasm` core.
// Colyseus-style `room.state.entities`, `onAdd`/`onRemove`/`onChange`, `onMessage`, and `reconnect()`.

const EVENT_NONE = 0;
const EVENT_SCHEMA_READY = 1;
const EVENT_STATE_UPDATED = 2;
const EVENT_MESSAGE = 4;
const EVENT_TIMED = 5;
const EVENT_SYNC_END = 7;
const EVENT_JOINED = 8;
const EVENT_PONG = 9;
const EVENT_COMMAND_ACK = 14;
const EVENT_AUTH_ERROR = 20;
/** Largest command, as in the protocol. */
const MAX_COMMAND_BYTES = 128;

/** Close code of a deliberate leave. */
const CLOSE_CONSENTED = 4000;

// What the core's session asks for (the `ACTION_*` codes of the client core).
const ACTION_NONE = 0;
const ACTION_OPEN = 1;
const ACTION_ABANDON = 2;
const ACTION_CLOSE = 3;
const ACTION_SEND = 4;
const ACTION_RECONNECTED = 6;
const ACTION_DROPPED = 7;
const ACTION_ATTEMPT_FAILED = 8;
const ACTION_LEFT = 9;
const ACTION_JOINED = 5;
/** How often to ask the core whether a clock ping is due. */
const CLOCK_POLL_MS = 50;
const MATCHMAKE_INVALID = -2147483648;

const KIND_REF = 5;

// Records of a change batch (see the `changes` module of the client core).
const CHANGE_GONE = 1;
const CHANGE_NEW = 2;
const CHANGE_ARRAY_LEN = 3;
const CHANGE_FIELD = 4;
const CHANGE_MAP_ENTRY = 5;
const CHANGE_ARRAY_ENTRY = 6;
const CHANGE_ROOT = 7;
const NODE_ENTITY = 1;
const NODE_MAP = 2;
const MAX_UNHANDLED_MESSAGES = 64;

const DEFAULT_RECONNECTION = { enabled: true, maxRetries: 5, minDelayMs: 500, maxDelayMs: 8000 };
const MAX_U32 = 0xffffffff;
const EVENT_BUFFER_TOO_SMALL = -2;
const FRAME_OVERHEAD = 16;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

let _wasmExports = null;

export async function loadCygWasm(wasmUrlOrBytes) {
  if (_wasmExports) return _wasmExports;
  let bytes;
  if (wasmUrlOrBytes instanceof Uint8Array || wasmUrlOrBytes instanceof ArrayBuffer) {
    bytes = wasmUrlOrBytes;
  } else {
    const url = wasmUrlOrBytes || new URL("./cyg_client.wasm", import.meta.url);
    if (
      typeof process !== "undefined" &&
      process.versions?.node &&
      url instanceof URL &&
      url.protocol === "file:"
    ) {
      const fs = await import("node:fs");
      bytes = fs.readFileSync(url);
    } else {
      const res = await fetch(url);
      bytes = await res.arrayBuffer();
    }
  }
  const { instance } = await WebAssembly.instantiate(bytes, {});
  _wasmExports = instance.exports;
  return _wasmExports;
}

/** Compiled game modules by content digest. */
const _moduleCache = new Map();

/** A no-op / trapping stub for every import of `module` (host imports the browser lacks). */
export function stubImports(module, { trap = false } = {}) {
  const imports = {};
  for (const { module: mod, name, kind } of WebAssembly.Module.imports(module)) {
    const ns = (imports[mod] ??= {});
    if (kind === "function") {
      ns[name] = trap
        ? () => {
            throw new Error(`host import ${mod}.${name} is not available in the browser`);
          }
        : () => 0;
    } else if (kind === "memory") {
      ns[name] = new WebAssembly.Memory({ initial: 1, maximum: 65536 });
    } else if (kind === "table") {
      ns[name] = new WebAssembly.Table({ initial: 0, element: "anyfunc" });
    } else if (kind === "global") {
      ns[name] = new WebAssembly.Global({ value: "i32", mutable: false }, 0);
    }
  }
  return imports;
}

/** Hex digest of the bytes, used when the join handshake gave none. */
async function bytesDigest(bytes) {
  const buf = await globalThis.crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Compile `source` (bytes or a Module), cached by `digest`, and instantiate it with
 * stubbed host imports so the one authoritative `game.wasm` runs in the browser.
 */
export async function instantiateGameWasm(source, { digest, trap = false } = {}) {
  let module;
  if (source instanceof WebAssembly.Module) {
    module = source;
  } else {
    const key = digest ?? (await bytesDigest(source));
    module = _moduleCache.get(key);
    if (!module) {
      module = await WebAssembly.compile(source);
      _moduleCache.set(key, module);
    }
  }
  return WebAssembly.instantiate(module, stubImports(module, { trap }));
}

export function clearWasmModuleCache() {
  _moduleCache.clear();
}

class WasmBridge {
  constructor(exports) {
    this.w = exports;
    this.ptr = exports.cyg_client_new();
    this.caps = { in: 0, out: 0, name: 0, ids: 0 };
    this._u8Buffer = null;
    this._u8 = null;
    this._dvBuffer = null;
    this._dv = null;
    this._ensure("in", 4096);
    this._ensure("out", 4096);
    this._ensure("name", 256);
    this._ensure("ids", 1024 * 4);
    this.metaPtr = exports.cyg_client_alloc(32);
  }

  /** A `Uint8Array` over wasm memory, rebuilt only when `memory.grow` replaces the buffer. */
  _memU8() {
    const buffer = this.w.memory.buffer;
    if (this._u8Buffer !== buffer) {
      this._u8Buffer = buffer;
      this._u8 = new Uint8Array(buffer);
    }
    return this._u8;
  }

  /** A `DataView` over wasm memory, rebuilt only when `memory.grow` replaces the buffer. */
  _memDV() {
    const buffer = this.w.memory.buffer;
    if (this._dvBuffer !== buffer) {
      this._dvBuffer = buffer;
      this._dv = new DataView(buffer);
    }
    return this._dv;
  }

  /** Grow one of the scratch buffers (`in`, `out`, `name`, `ids`) to at least `len` bytes. */
  _ensure(slot, len) {
    const cap = this.caps[slot];
    if (len <= cap) return;
    let next = cap || len;
    while (next < len) next *= 2;
    const key = `${slot}Ptr`;
    if (this[key]) this.w.cyg_client_dealloc(this[key], cap);
    this[key] = this.w.cyg_client_alloc(next);
    this.caps[slot] = next;
  }

  _writeIn(bytes) {
    this._ensure("in", bytes.byteLength);
    this._memU8().set(bytes, this.inPtr);
    return bytes.byteLength;
  }

  _writeName(name) {
    const k = textEncoder.encode(name);
    this._ensure("name", k.byteLength);
    this._memU8().set(k, this.namePtr);
    return k.byteLength;
  }

  encodeInput(bytes, reliable, tick) {
    this._ensure("out", bytes.byteLength + FRAME_OVERHEAD);
    const len = this._writeIn(bytes);
    const n = this.w.cyg_client_encode_input(
      this.ptr,
      reliable ? 1 : 0,
      tick >>> 0,
      this.inPtr,
      len,
      this.outPtr,
      this.caps.out
    );
    return this._memU8().slice(this.outPtr, this.outPtr + n);
  }

  encodeMsg(type, bytes) {
    const kLen = this._writeName(type);
    this._ensure("out", kLen + bytes.byteLength + FRAME_OVERHEAD);
    const len = this._writeIn(bytes);
    const n = this.w.cyg_client_encode_msg(
      this.ptr,
      this.namePtr,
      kLen,
      this.inPtr,
      len,
      this.outPtr,
      this.caps.out
    );
    return this._memU8().slice(this.outPtr, this.outPtr + n);
  }

  feedPacket(bytes) {
    const len = this._writeIn(bytes);
    this.w.cyg_client_feed_packet(this.ptr, this.inPtr, len);
  }

  popEvent() {
    const aPtr = this.metaPtr;
    const bPtr = this.metaPtr + 4;
    const nLenPtr = this.metaPtr + 8;
    const dLenPtr = this.metaPtr + 12;
    for (;;) {
      this._memU8().fill(0, this.metaPtr, this.metaPtr + 16);
      const kind = this.w.cyg_client_pop_event(
        this.ptr,
        aPtr,
        bPtr,
        this.namePtr,
        this.caps.name,
        nLenPtr,
        this.outPtr,
        this.caps.out,
        dLenPtr
      );
      if (kind === EVENT_NONE) return null;
      const dv = this._memDV();
      const nLen = dv.getInt32(nLenPtr, true);
      const dLen = dv.getInt32(dLenPtr, true);
      if (kind === EVENT_BUFFER_TOO_SMALL) {
        // The event is still queued; negative lengths report the required sizes.
        this._ensure("name", Math.abs(nLen));
        this._ensure("out", Math.abs(dLen));
        continue;
      }
      const a = dv.getUint32(aPtr, true);
      const b = dv.getUint32(bPtr, true);
      const u8 = this._memU8();
      return {
        kind,
        a,
        b,
        name: nLen > 0 ? textDecoder.decode(u8.subarray(this.namePtr, this.namePtr + nLen)) : "",
        data: dLen > 0 ? u8.slice(this.outPtr, this.outPtr + dLen) : new Uint8Array(0),
      };
    }
  }

  schemaFields() {
    let n = this.w.cyg_client_schema_desc(this.ptr, this.outPtr, this.caps.out);
    if (n < -1) {
      this._ensure("out", -n);
      n = this.w.cyg_client_schema_desc(this.ptr, this.outPtr, this.caps.out);
    }
    if (n <= 0) return [];
    const desc = textDecoder.decode(this._memU8().subarray(this.outPtr, this.outPtr + n));
    return desc
      .split(",")
      .map((part) => {
        const [id, kind, name] = part.split(":");
        return { id: Number(id), kind: Number(kind), name };
      })
      .filter((f) => Boolean(f.name));
  }

  entityIds() {
    const total = this.w.cyg_client_entity_ids(this.ptr, 0, 0);
    this._ensure("ids", total * 4);
    const count = this.w.cyg_client_entity_ids(this.ptr, this.idsPtr, total);
    const dv = this._memDV();
    const ids = [];
    for (let i = 0; i < count; i++) {
      ids.push(dv.getInt32(this.idsPtr + i * 4, true));
    }
    return ids;
  }

  getF32(entityId, name) {
    const kLen = this._writeName(name);
    if (this.w.cyg_client_get_f32(this.ptr, entityId, this.namePtr, kLen, this.metaPtr)) {
      return this._memDV().getFloat32(this.metaPtr, true);
    }
    return undefined;
  }

  getI32(entityId, name) {
    const kLen = this._writeName(name);
    if (this.w.cyg_client_get_i32(this.ptr, entityId, this.namePtr, kLen, this.metaPtr)) {
      return this._memDV().getInt32(this.metaPtr, true);
    }
    return undefined;
  }

  getBool(entityId, name) {
    const kLen = this._writeName(name);
    if (this.w.cyg_client_get_bool(this.ptr, entityId, this.namePtr, kLen, this.metaPtr)) {
      return this._memDV().getInt32(this.metaPtr, true) !== 0;
    }
    return undefined;
  }

  getStr(entityId, name) {
    const kLen = this._writeName(name);
    const read = () =>
      this.w.cyg_client_get_str(this.ptr, entityId, this.namePtr, kLen, this.outPtr, this.caps.out);
    let n = read();
    if (n < -1) {
      this._ensure("out", -n);
      n = read();
    }
    return n >= 0 ? textDecoder.decode(this._memU8().subarray(this.outPtr, this.outPtr + n)) : undefined;
  }

  predictInput(seq, dx, dy, dz, dt) {
    this.w.cyg_client_predict_input(this.ptr, seq >>> 0, dx, dy, dz, dt);
  }

  reconcile(ackSeq, sx, sy, sz) {
    this.w.cyg_client_reconcile(this.ptr, ackSeq >>> 0, sx, sy, sz);
  }

  stepVisual(dt, decayRate = 12.0) {
    this.w.cyg_client_step_visual(this.ptr, dt, decayRate, this.metaPtr);
    const dv = this._memDV();
    return [
      dv.getFloat32(this.metaPtr, true),
      dv.getFloat32(this.metaPtr + 4, true),
      dv.getFloat32(this.metaPtr + 8, true),
    ];
  }

  interpPush(entityId, serverMs, x, y, z = 0) {
    this.w.cyg_client_interp_push(this.ptr, entityId, serverMs >>> 0, x, y, z);
  }

  interpSample(entityId, renderMs) {
    if (this.w.cyg_client_interp_sample(this.ptr, entityId, renderMs, this.metaPtr)) {
      const dv = this._memDV();
      return [
        dv.getFloat32(this.metaPtr, true),
        dv.getFloat32(this.metaPtr + 4, true),
        dv.getFloat32(this.metaPtr + 8, true),
      ];
    }
    return null;
  }

  trackChanges() {
    this.w.cyg_client_track_changes(this.ptr);
  }

  /** A reader over the next change batch, or null if there is nothing new. */
  takeChanges() {
    const take = () => this.w.cyg_client_take_changes(this.ptr, this.outPtr, this.caps.out);
    let n = take();
    if (n < 0) {
      this._ensure("out", -n);
      n = take();
    }
    return n > 0 ? new BinaryReader(this._memU8().slice(this.outPtr, this.outPtr + n)) : null;
  }

  beginResync() {
    this.w.cyg_client_begin_resync(this.ptr);
  }

  encodePing(nonce) {
    const n = this.w.cyg_client_encode_ping(this.ptr, nonce >>> 0, this.outPtr, this.caps.out);
    return this._memU8().slice(this.outPtr, this.outPtr + n);
  }

  sessionStart({ enabled, maxRetries, minDelayMs, maxDelayMs }, resumable) {
    const u32 = (n) => Math.min(Math.max(Number(n) || 0, 0), MAX_U32) >>> 0;
    this.w.cyg_client_session_start(
      this.ptr,
      enabled ? 1 : 0,
      u32(maxRetries),
      u32(minDelayMs),
      u32(maxDelayMs),
      resumable ? 1 : 0,
      performance.now()
    );
  }

  sessionClosed(code) {
    this.w.cyg_client_session_closed(this.ptr, code, performance.now());
  }

  sessionTick() {
    this.w.cyg_client_session_tick(this.ptr, performance.now());
  }

  sessionReconnect() {
    return this.w.cyg_client_session_reconnect(this.ptr, performance.now()) !== 0;
  }

  sessionLeave(consented) {
    this.w.cyg_client_session_leave(this.ptr, consented ? 1 : 0);
  }

  /** True if the core kept the frame to send after reconnecting. */
  sessionHolding() {
    return this.w.cyg_client_session_holding(this.ptr) !== 0;
  }

  sessionHold(frame) {
    if (!this.sessionHolding()) return false;
    const len = this._writeIn(frame);
    return this.w.cyg_client_session_hold(this.ptr, this.inPtr, len) !== 0;
  }

  /** Milliseconds until the session wants a tick, or null. */
  sessionDelay() {
    const at = this.w.cyg_client_session_deadline(this.ptr);
    return at < 0 ? null : Math.max(0, Math.ceil(at - performance.now()));
  }

  sessionAction() {
    const aPtr = this.metaPtr;
    const lenPtr = this.metaPtr + 4;
    for (;;) {
      const kind = this.w.cyg_client_session_poll(
        this.ptr,
        aPtr,
        this.outPtr,
        this.caps.out,
        lenPtr
      );
      if (kind === ACTION_NONE) return null;
      const length = this._memDV().getInt32(lenPtr, true);
      if (kind === EVENT_BUFFER_TOO_SMALL) {
        this._ensure("out", -length);
        continue;
      }
      return {
        kind,
        a: this._memDV().getUint32(aPtr, true),
        data: kind === ACTION_SEND ? this._memU8().slice(this.outPtr, this.outPtr + length) : null,
      };
    }
  }

  setTime(nowMs) {
    this.w.cyg_client_set_time(this.ptr, nowMs);
  }

  /** A clock ping to send now, or null if none is due. */
  clockPing(nowMs) {
    const n = this.w.cyg_client_clock_ping(this.ptr, nowMs, this.outPtr, this.caps.out);
    return n > 0 ? this._memU8().slice(this.outPtr, this.outPtr + n) : null;
  }

  serverTime(nowMs) {
    const time = this.w.cyg_client_server_time(this.ptr, nowMs);
    return time < 0 ? undefined : time;
  }

  clockRoundTrip() {
    const time = this.w.cyg_client_clock_round_trip(this.ptr);
    return time < 0 ? undefined : time;
  }

  stateTime() {
    // `[tick u32][padding][server ms f64]`
    const at = this.metaPtr + 16;
    if (!this.w.cyg_client_state_time(this.ptr, at, at + 8)) return undefined;
    const view = this._memDV();
    return { tick: view.getUint32(at, true), serverTime: view.getFloat64(at + 8, true) };
  }

  interpolate(name, angleTurn, snap) {
    const length = this._writeName(name);
    this.w.cyg_client_interpolate(this.ptr, this.namePtr, length, angleTurn, snap);
  }

  setInterpolation(delayMs, maxExtrapolationMs) {
    this.w.cyg_client_set_interpolation(this.ptr, delayMs, maxExtrapolationMs);
  }

  setCurved(curved) {
    this.w.cyg_client_set_interpolation_curve(this.ptr, curved ? 1 : 0);
  }

  tickRate() {
    return this.w.cyg_client_tick_rate(this.ptr) || undefined;
  }

  /** The latest commands again if they are overdue, or null. */
  resendCommands(nowMs) {
    this._ensure("out", 2048);
    const n = this.w.cyg_client_resend_commands(this.ptr, nowMs, this.outPtr, this.caps.out);
    return n > 0 ? this._memU8().slice(this.outPtr, this.outPtr + n) : null;
  }

  renderTime(nowMs) {
    const time = this.w.cyg_client_render_time(this.ptr, nowMs);
    return time < 0 ? undefined : time;
  }

  sample(entityId, name, timeMs) {
    const length = this._writeName(name);
    const out = this.metaPtr;
    if (!this.w.cyg_client_sample(this.ptr, entityId, this.namePtr, length, timeMs, out)) {
      return undefined;
    }
    return this._memDV().getFloat32(out, true);
  }

  /** The frame carrying the new command and those not yet acknowledged. */
  command(bytes) {
    // A frame repeats up to eight commands.
    this._ensure("out", 2048);
    const length = this._writeIn(bytes);
    const n = this.w.cyg_client_command(this.ptr, this.inPtr, length, this.outPtr, this.caps.out);
    return n > 0 ? this._memU8().slice(this.outPtr, this.outPtr + n) : null;
  }

  lastCommand() {
    return this.w.cyg_client_last_command(this.ptr) >>> 0;
  }

  pendingCommands() {
    const commands = [];
    const count = this.w.cyg_client_pending_command_count(this.ptr);
    this._ensure("out", MAX_COMMAND_BYTES);
    for (let i = 0; i < count; i++) {
      const at = this.metaPtr;
      const n = this.w.cyg_client_pending_command(this.ptr, i, at, this.outPtr, this.caps.out);
      if (n < 0) break;
      const number = this._memDV().getUint32(at, true);
      commands.push({ number, data: this._memU8().slice(this.outPtr, this.outPtr + n) });
    }
    return commands;
  }

  predict(entityId, fields) {
    this.w.cyg_client_predict(this.ptr, entityId);
    for (const { name, angle, snap } of fields) {
      const length = this._writeName(name);
      this.w.cyg_client_predict_field(this.ptr, this.namePtr, length, angle, snap);
    }
  }

  stopPredicting() {
    this.w.cyg_client_stop_predicting(this.ptr);
  }

  /** Where value arrays are passed: up to 32 floats. */
  get _valuesPtr() {
    return (this.floatsPtr ??= this.w.cyg_client_alloc(32 * 4 + 4));
  }

  _readValues(count) {
    return Array.from(new Float32Array(this.w.memory.buffer, this._valuesPtr, count));
  }

  _writeValues(values) {
    new Float32Array(this.w.memory.buffer, this._valuesPtr, values.length).set(values);
  }

  /** `{ values, revision }` of the server, or null. */
  predictionServer() {
    const at = this._valuesPtr;
    const count = this.w.cyg_client_prediction_server(this.ptr, at, 32, this.metaPtr);
    if (!count) return null;
    const revision = this._memDV().getUint32(this.metaPtr, true);
    return { values: this._readValues(count), revision };
  }

  predicted() {
    const at = this._valuesPtr;
    const count = this.w.cyg_client_predicted(this.ptr, at, 32);
    return count ? this._readValues(count) : null;
  }

  setPredicted(values) {
    this._writeValues(values);
    this.w.cyg_client_set_predicted(this.ptr, this._valuesPtr, values.length);
  }

  correctPrediction(values) {
    this._writeValues(values);
    this.w.cyg_client_correct_prediction(this.ptr, this._valuesPtr, values.length);
  }

  predictionView(dt, rate, part = 1) {
    const at = this._valuesPtr;
    const count = this.w.cyg_client_prediction_view_between(this.ptr, dt, rate, part, at, 32);
    return count ? this._readValues(count) : null;
  }

  spawnPredict(kind, token, pos, vel) {
    return this.w.cyg_client_spawn_predict(
      this.ptr,
      kind ?? 0,
      BigInt(token ?? 0),
      pos?.[0] ?? 0,
      pos?.[1] ?? 0,
      pos?.[2] ?? 0,
      vel?.[0] ?? 0,
      vel?.[1] ?? 0,
      vel?.[2] ?? 0,
    );
  }

  confirmSpawnFifo(kind, serverEntityId, serverBornMs = -1) {
    return this.w.cyg_client_spawn_confirm_fifo(
      this.ptr,
      kind ?? -1,
      serverEntityId,
      serverBornMs,
    );
  }

  confirmSpawnToken(token, serverEntityId, serverBornMs = -1) {
    return this.w.cyg_client_spawn_confirm_token(
      this.ptr,
      BigInt(token ?? 0),
      serverEntityId,
      serverBornMs,
    );
  }

  tickSpawns(nowMs, dtSec) {
    this.w.cyg_client_spawn_tick(this.ptr, nowMs, dtSec);
  }

  spawnPos(localId) {
    const at = this._valuesPtr;
    if (!this.w.cyg_client_spawn_pos(this.ptr, localId, at)) return null;
    return this._readValues(3);
  }

  spawnServerId(localId) {
    const id = this.w.cyg_client_spawn_server_id(this.ptr, localId);
    return id >= 0 ? id : null;
  }

  predictEvent(channelId, key = 0, simBorn = true, graceTicks = 0) {
    return this.w.cyg_client_event_predict(
      this.ptr,
      channelId,
      BigInt(key ?? 0),
      simBorn ? 1 : 0,
      graceTicks,
    ) === 1;
  }

  confirmEvent(channelId, key) {
    return key !== undefined
      ? this.w.cyg_client_event_confirm(this.ptr, channelId, BigInt(key)) === 1
      : this.w.cyg_client_event_confirm_channel(this.ptr, channelId) === 1;
  }

  rejectEvent(channelId, key = 0) {
    return this.w.cyg_client_event_reject(this.ptr, channelId, BigInt(key ?? 0)) === 1;
  }

  tickPredictedEvents(nowMs) {
    this.w.cyg_client_event_tick(this.ptr, nowMs);
  }

  hasPredictedEvent(channelId, key = 0) {
    return this.w.cyg_client_event_has(this.ptr, channelId, BigInt(key ?? 0)) === 1;
  }

  driftStatus(tolerance = 0) {
    return this.w.cyg_client_drift_status(this.ptr, tolerance);
  }

  driftMetrics() {
    if (!this.w.cyg_client_drift_metrics(this.ptr, this.metaPtr, this.metaPtr + 4)) return null;
    const dv = this._memDV();
    return { ema: dv.getFloat32(this.metaPtr, true), peak: dv.getFloat32(this.metaPtr + 4, true) };
  }

  reckon(entityId, field, time, maxExtrapMs = 100) {
    const length = this._writeName(field);
    const v = this.w.cyg_client_reckon_f32(this.ptr, entityId, this.namePtr, length, time, maxExtrapMs);
    return Number.isNaN(v) ? undefined : v;
  }

  simBind(entityId, field, angle = 0, snap = 0) {
    const length = this._writeName(field);
    return this.w.cyg_client_sim_bind(this.ptr, entityId, this.namePtr, length, angle, snap) === 1;
  }

  simClear() {
    this.w.cyg_client_sim_clear(this.ptr);
  }

  simServer() {
    const at = this._valuesPtr;
    const count = this.w.cyg_client_sim_server(this.ptr, at, 32, this.metaPtr);
    if (!count) return null;
    return { values: this._readValues(count), revision: this._memDV().getUint32(this.metaPtr, true) };
  }

  simCorrect(values) {
    this._writeValues(values);
    this.w.cyg_client_sim_correct(this.ptr, this._valuesPtr, values.length);
  }

  simAdvance(values) {
    this._writeValues(values);
    this.w.cyg_client_sim_advance(this.ptr, this._valuesPtr, values.length);
  }

  simView(dt, rate) {
    const at = this._valuesPtr;
    const count = this.w.cyg_client_sim_view(this.ptr, dt, rate, at, 32);
    return count ? this._readValues(count) : null;
  }

  /**
   * Call a matchmaking function: `args` are strings (passed as pointer and
   * length) and numbers. Returns its text, or null if it has no answer.
   */
  matchmake(name, ...args) {
    const encoded = args.map((a) => (typeof a === "string" ? textEncoder.encode(a) : a));
    const total = encoded.reduce((n, a) => n + (a.byteLength ?? 0), 0);
    this._ensure("in", total);
    const params = [];
    let at = this.inPtr;
    for (const a of encoded) {
      if (typeof a === "number") {
        params.push(a);
        continue;
      }
      this._memU8().set(a, at);
      params.push(at, a.byteLength);
      at += a.byteLength;
    }
    const call = () => this.w[name](...params, this.outPtr, this.caps.out);
    let n = call();
    if (n < 0 && n !== MATCHMAKE_INVALID) {
      this._ensure("out", -n);
      n = call();
    }
    if (n < 0) return null;
    return textDecoder.decode(this._memU8().subarray(this.outPtr, this.outPtr + n));
  }

  destroy() {
    if (this.ptr) {
      this.w.cyg_client_free(this.ptr);
      this.ptr = 0;
    }
  }
}

/**
 * Every wire scalar once: byte size, `DataView` setter/getter, and (for integers) the
 * range a value must be in. `bool` is one byte; 64-bit values go through `BigInt`.
 */
const SCALARS = {
  i8: { size: 1, set: "setInt8", get: "getInt8", lo: -128, hi: 127 },
  u8: { size: 1, set: "setUint8", get: "getUint8", lo: 0, hi: 255 },
  bool: { size: 1, set: "setUint8", get: "getUint8" },
  i16: { size: 2, set: "setInt16", get: "getInt16", lo: -32768, hi: 32767 },
  u16: { size: 2, set: "setUint16", get: "getUint16", lo: 0, hi: 65535 },
  i32: { size: 4, set: "setInt32", get: "getInt32", lo: -2147483648, hi: 2147483647 },
  u32: { size: 4, set: "setUint32", get: "getUint32", lo: 0, hi: 4294967295 },
  i64: { size: 8, set: "setBigInt64", get: "getBigInt64", big: true },
  u64: { size: 8, set: "setBigUint64", get: "getBigUint64", big: true },
  f32: { size: 4, set: "setFloat32", get: "getFloat32", float: true },
  f64: { size: 8, set: "setFloat64", get: "getFloat64", float: true },
};

/** Bytes a field of `ty` takes at least (vec2/vec3 are two/three `f32`). */
const WIRE_SCALAR_SIZE = {
  ...Object.fromEntries(Object.entries(SCALARS).map(([k, v]) => [k, v.size])),
  vec2: 8,
  vec3: 12,
};

/** A growable little-endian byte buffer: one `Uint8Array` + `DataView`, no per-value allocation. */
class Writer {
  constructor(capacity = 64) {
    this.buf = new Uint8Array(capacity);
    this.dv = new DataView(this.buf.buffer);
    this.length = 0;
  }

  _reserve(n) {
    const need = this.length + n;
    if (need <= this.buf.length) return;
    const next = new Uint8Array(Math.max(need, this.buf.length * 2));
    next.set(this.buf.subarray(0, this.length));
    this.buf = next;
    this.dv = new DataView(next.buffer);
  }

  /** One scalar of `ty` (a `SCALARS` key); 64-bit types take any `BigInt`-able value. */
  scalar(ty, value) {
    const sc = SCALARS[ty];
    this._reserve(sc.size);
    if (sc.big) {
      const big = BigInt(value);
      this.dv[sc.set](this.length, ty === "u64" ? BigInt.asUintN(64, big) : BigInt.asIntN(64, big), true);
    } else if (ty === "bool") {
      this.buf[this.length] = value ? 1 : 0;
    } else {
      this.dv[sc.set](this.length, value, true);
    }
    this.length += sc.size;
  }

  u8(value) {
    this._reserve(1);
    this.buf[this.length++] = value;
  }

  /** A `u16` count, at most 65535. */
  count16(n) {
    this.scalar("u16", n);
  }

  /** Raw bytes. */
  bytes(bytes) {
    this._reserve(bytes.length);
    this.buf.set(bytes, this.length);
    this.length += bytes.length;
  }

  /** `u8` length (<= 255 bytes, cut on a UTF-8 char boundary like Rust) then the bytes. */
  text8(value) {
    let bytes = textEncoder.encode(String(value));
    if (bytes.length > 255) {
      let n = 255;
      while (n > 0 && (bytes[n] & 0xc0) === 0x80) n--;
      bytes = bytes.subarray(0, n);
    }
    this.u8(bytes.length);
    this.bytes(bytes);
  }

  /** The written bytes, as a fresh `Uint8Array`. */
  finish() {
    return this.buf.slice(0, this.length);
  }
}

class BinaryReader {
  constructor(bytes) {
    this.bytes = bytes;
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.pos = 0;
  }

  u8() {
    return this.bytes[this.pos++];
  }

  u16() {
    const v = this.view.getUint16(this.pos, true);
    this.pos += 2;
    return v;
  }

  u32() {
    const v = this.view.getUint32(this.pos, true);
    this.pos += 4;
    return v;
  }

  i32() {
    const v = this.view.getInt32(this.pos, true);
    this.pos += 4;
    return v;
  }

  f32() {
    const v = this.view.getFloat32(this.pos, true);
    this.pos += 4;
    return v;
  }

  i64() {
    const v = Number(this.view.getBigInt64(this.pos, true));
    this.pos += 8;
    return v;
  }

  u64() {
    const v = Number(this.view.getBigUint64(this.pos, true));
    this.pos += 8;
    return v;
  }

  f64() {
    const v = this.view.getFloat64(this.pos, true);
    this.pos += 8;
    return v;
  }

  text() {
    const length = this.u16();
    const v = textDecoder.decode(this.bytes.subarray(this.pos, this.pos + length));
    this.pos += length;
    return v;
  }

  /** A typed value, or null for an absent field or entry. */
  value() {
    const kind = this.u8();
    if (kind === 1) return { kind, value: this.i32() };
    if (kind === 2) return { kind, value: this.f32() };
    if (kind === 3) return { kind, value: this.u8() !== 0 };
    if (kind === 4) return { kind, value: this.text() };
    if (kind === KIND_REF) return { kind, value: this.i32() };
    if (kind === 6) return { kind, value: this.i64() };
    if (kind === 7) return { kind, value: this.u64() };
    if (kind === 8) return { kind, value: this.f64() };
    if (kind === 9) return { kind, value: { x: this.f32(), y: this.f32() } };
    if (kind === 10) return { kind, value: { x: this.f32(), y: this.f32(), z: this.f32() } };
    return null;
  }
}

class Listeners {
  constructor() {
    this.items = [];
  }

  /**
   * A call to the listeners registered now: callbacks added while a batch is
   * being announced do not hear that batch again.
   */
  defer(...args) {
    const items = this.items;
    return () => {
      for (const cb of items) cb(...args);
    };
  }

  add(cb) {
    this.items = [...this.items, cb];
    return () => {
      this.items = this.items.filter((f) => f !== cb);
    };
  }

  emit(...args) {
    for (const cb of this.items) cb(...args);
  }
}

class EntityView {
  constructor(id) {
    this.id = id;
    Object.defineProperties(this, {
      _changeListeners: { value: new Listeners() },
      _fieldListeners: { value: new Map() },
    });
  }

  onChange(cb) {
    return this._changeListeners.add(cb);
  }

  /** Watch one field; called at once if it already has a value. */
  listen(field, cb, immediate = true) {
    let listeners = this._fieldListeners.get(field);
    if (!listeners) this._fieldListeners.set(field, (listeners = new Listeners()));
    const off = listeners.add(cb);
    if (immediate && this[field] !== undefined) cb(this[field], undefined);
    return off;
  }

  _deferChange() {
    return this._changeListeners.defer(this);
  }

  _deferField(field, value, previous) {
    return this._fieldListeners.get(field)?.defer(value, previous);
  }
}

/** Shared add / remove / change notifications of synced collections. */
function addCollectionEvents(target) {
  Object.defineProperties(target, {
    _add: { value: new Listeners() },
    _remove: { value: new Listeners() },
    _change: { value: new Listeners() },
  });
}

const _snaps = new WeakMap();
const lerp = (a, b, t) => a + (b - a) * t;

/**
 * Remote-entity snapshot interpolation: numeric fields blend between the two
 * latest distinct snapshots (`alpha` 0..1; above 1 extrapolates, clamped to 2).
 */
function interpolatedOf(collection, alpha) {
  let snap = _snaps.get(collection);
  if (!snap) _snaps.set(collection, (snap = { prev: new Map(), curr: new Map() }));
  const now = new Map();
  const entries = collection instanceof Map ? collection.entries() : [...collection].entries();
  for (const [key, entity] of entries) {
    const f = {};
    for (const k of Object.keys(entity)) if (typeof entity[k] === "number") f[k] = entity[k];
    now.set(key, f);
  }
  let same = now.size === snap.curr.size;
  if (same) {
    outer: for (const [key, f] of now) {
      const c = snap.curr.get(key);
      if (!c) { same = false; break; }
      for (const k in f) if (f[k] !== c[k]) { same = false; break outer; }
    }
  }
  if (!same) {
    snap.prev = snap.curr;
    snap.curr = now;
  }
  const t = Math.min(Math.max(alpha, 0), 2);
  const out = new Map();
  for (const [key, c] of snap.curr) {
    const p = snap.prev.get(key) ?? c;
    const o = {};
    for (const k in c) o[k] = k in p ? lerp(p[k], c[k], t) : c[k];
    out.set(key, o);
  }
  return out;
}

class EntityCollection extends Map {
  constructor() {
    super();
    addCollectionEvents(this);
  }

  onAdd(cb, triggerExisting = true) {
    const off = this._add.add(cb);
    if (triggerExisting) {
      for (const [key, value] of this.entries()) cb(value, key);
    }
    return off;
  }

  onRemove(cb) {
    return this._remove.add(cb);
  }

  onChange(cb) {
    return this._change.add(cb);
  }

  interpolated(alpha = 1) {
    return interpolatedOf(this, alpha);
  }
}

/** A synced `MapSchema`. */
export class MapView extends EntityCollection {}

/** A synced `ArraySchema`. */
export class ArrayView extends Array {
  // `map`, `filter` and friends return plain arrays.
  static get [Symbol.species]() {
    return Array;
  }

  constructor() {
    super();
    addCollectionEvents(this);
  }

  onAdd(cb, triggerExisting = true) {
    const off = this._add.add(cb);
    if (triggerExisting) this.forEach((value, index) => cb(value, index));
    return off;
  }

  onRemove(cb) {
    return this._remove.add(cb);
  }

  onChange(cb) {
    return this._change.add(cb);
  }

  interpolated(alpha = 1) {
    return interpolatedOf(this, alpha);
  }
}

/** Bytes as they are, strings as UTF-8, other values as JSON. */
function encodePayload(data) {
  if (typeof data === "string") return textEncoder.encode(data);
  if (data instanceof Uint8Array) return data;
  return data === undefined ? new Uint8Array(0) : textEncoder.encode(JSON.stringify(data));
}

function decodeMessageValue(bytes) {
  if (!bytes || bytes.length === 0) return "";
  try {
    const str = textDecoder.decode(bytes, { fatal: true });
    if (str.startsWith("{") || str.startsWith("[")) {
      try {
        return JSON.parse(str);
      } catch {
        return str;
      }
    }
    return str;
  } catch {
    return bytes;
  }
}

/** `[{ name, angle: full turn or 0, snap }]` from any way of naming fields. */
function fieldRules(fields) {
  const named =
    typeof fields === "string" || Array.isArray(fields)
      ? [fields].flat().map((name) => [name, {}])
      : Object.entries(fields);
  const turns = { degrees: 360, radians: 2 * Math.PI };
  return named.map(([name, rule]) => ({
    name,
    angle: turns[rule.angle] ?? Number(rule.angle ?? 0),
    snap: Number(rule.snap ?? 0),
  }));
}

function readWasmFields(exports) {
  const memory = exports.memory;
  if (!memory) return null;
  let ptr = 0;
  let len = 0;
  if (typeof exports.cyg_fields_ptr === "function" && typeof exports.cyg_fields_len === "function") {
    ptr = exports.cyg_fields_ptr() >>> 0;
    len = exports.cyg_fields_len() >>> 0;
  } else if (typeof exports.cyg_fields === "function") {
    const packed = exports.cyg_fields();
    if (typeof packed === "bigint") {
      ptr = Number(packed & 0xffffffffn);
      len = Number((packed >> 32n) & 0xffffffffn);
    } else if (typeof packed === "number" && packed > 0) {
      const u8 = new Uint8Array(memory.buffer, packed >>> 0);
      let end = 0;
      while (end < u8.length && u8[end] !== 0) end++;
      len = end;
      ptr = packed >>> 0;
    }
  }
  if (len === 0) return null;
  const text = textDecoder.decode(new Uint8Array(memory.buffer, ptr, len)).trim();
  if (!text) return null;
  if (text.startsWith("[")) return JSON.parse(text);
  return text.split(",").map((s) => s.trim()).filter(Boolean);
}

/** The prediction of one entity; see `Room.predict`. */
/** Largest world snapshot kept with one command (the client core's limit too). */
const MAX_WORLD_BYTES = 4096;

/**
 * Encode `value` as `type` of a `cyg_world_schema` (see `#[derive(PredictWorld)]`):
 * scalars, `{ fields }` structs and `{ vec, max }` lists (`u16` count first), all
 * little-endian. Throws on a missing field or a list over its `max`.
 */
function encodeWorldValue(type, value, out, path) {
  if (typeof type === "string") {
    const sc = SCALARS[type];
    if (!sc) throw new Error(`world.${path}: unknown type ${type}`);
    if (sc.float) {
      if (typeof value !== "number") throw new Error(`world.${path}: expected a number`);
    } else if (sc.big) {
      let big;
      try {
        big = BigInt(value);
      } catch {
        throw new Error(`world.${path}: expected an integer`);
      }
      const limit = type === "u64" ? [0n, 2n ** 64n - 1n] : [-(2n ** 63n), 2n ** 63n - 1n];
      if (big < limit[0] || big > limit[1]) throw new Error(`world.${path}: ${type} out of range`);
      value = big;
    } else if (type !== "bool" && (!Number.isInteger(value) || value < sc.lo || value > sc.hi)) {
      throw new Error(`world.${path}: expected ${type}`);
    }
    out.scalar(type, value);
    return;
  }
  if (value === null || typeof value !== "object") throw new Error(`world.${path}: expected an object`);
  if (type.vec !== undefined) {
    if (!Array.isArray(value)) throw new Error(`world.${path}: expected an array`);
    if (value.length > type.max) {
      throw new Error(`world.${path}: ${value.length} items, at most ${type.max}`);
    }
    out.count16(value.length);
    value.forEach((item, i) => encodeWorldValue(type.vec, item, out, `${path}[${i}]`));
    return;
  }
  for (const field of type.fields) {
    if (!(field.name in value)) throw new Error(`world.${path}: missing field "${field.name}"`);
    encodeWorldValue(field.type, value[field.name], out, `${path}.${field.name}`);
  }
}

/** The bytes of a world snapshot: given as bytes, or encoded from an object by `schema`. */
function encodeWorld(schema, snapshot) {
  if (snapshot instanceof Uint8Array) return snapshot;
  if (!schema) throw new Error("a world object needs the module's cyg_world_schema");
  const out = new Writer();
  encodeWorldValue(schema, snapshot, out, "");
  return out.finish();
}

class Prediction {
  constructor(room, names, step, smoothing, betweenTicks, world) {
    this._room = room;
    this._names = names;
    this._step = step;
    this._smoothing = smoothing;
    this._replayed = 0;
    this._drawnAt = undefined;
    this._betweenTicks = betweenTicks;
    this._commandAt = undefined;
    /** `{ get(ctx), encode(snapshot) }` for a world-aware step, else undefined. */
    this._world = world;
    /** Frozen per-command world bytes, by command number: client-only, never sent. */
    this._worlds = new Map();
  }

  get _core() {
    const room = this._room;
    return room._prediction === this && room.core.ptr ? room.core : null;
  }

  _object(values) {
    return Object.fromEntries(this._names.map((name, i) => [name, values[i]]));
  }

  /** One command applied to `values`, rounded as the server's floats are. */
  _apply(values, command, world) {
    const state = this._object(values);
    const next = this._step(state, command, world) ?? state;
    return this._names.map((name) => Math.fround(next[name]));
  }

  /** Forget the worlds of commands the server has answered (or a reconnect dropped). */
  _prune(pending) {
    if (this._worlds.size === 0) return;
    const numbers = new Set((pending ?? this._core?.pendingCommands() ?? []).map((c) => c.number));
    for (const number of this._worlds.keys()) if (!numbers.has(number)) this._worlds.delete(number);
  }

  /** Rebuild the prediction if newer server values have arrived. */
  _sync(core) {
    const server = core.predictionServer();
    if (!server || server.revision === this._replayed) return;
    let values = server.values;
    const pending = core.pendingCommands();
    // Every replay hands the step the same frozen bytes it saw when it was issued.
    for (const { number, data } of pending) {
      values = this._apply(values, data, this._worlds.get(number));
    }
    this._prune(pending);
    this._replayed = server.revision;
    core.correctPrediction(values);
  }

  /** Commands whose frozen world is still held (until the server answers them). */
  get pendingWorlds() {
    this._prune();
    return this._worlds.size;
  }

  /**
   * Send this tick's command (as `Room.sendCommand`) and apply it at once.
   * Returns its number, or undefined while not connected.
   */
  command(data, options) {
    const core = this._core;
    if (!core) return undefined;
    // Onto the newest server values first, without the new command.
    this._sync(core);
    const body = encodePayload(data);
    // The world is taken before anything is sent, so a bad one sends nothing.
    let world;
    if (this._world) {
      const expected = core.lastCommand() + 1;
      const room = this._room;
      const snapshot =
        options?.world ??
        this._world.get({
          seq: expected,
          entity: this._entity,
          serverTime: room.serverTime,
          tick: room.stateTime?.tick,
        });
      if (snapshot !== undefined) {
        world = this._world.encode(snapshot);
        if (world.length > MAX_WORLD_BYTES) {
          throw new Error(`a world snapshot is at most ${MAX_WORLD_BYTES} bytes`);
        }
        // A copy: the caller may reuse its buffer, and replays must see these bytes.
        world = world.slice();
      }
    }
    const number = this._room.sendCommand(body);
    const values = core.predicted();
    if (number !== undefined && world) this._worlds.set(number, world);
    if (number !== undefined && values) {
      core.setPredicted(this._apply(values, body, world));
      this._commandAt = performance.now();
    }
    return number;
  }

  /** The exact prediction, or undefined until the entity has been seen. */
  get state() {
    const core = this._core;
    if (!core) return undefined;
    this._sync(core);
    const values = core.predicted();
    return values ? this._object(values) : undefined;
  }

  /**
   * What to draw this frame: the prediction with corrections eased in. `dt` is
   * the seconds since the last call, measured if left out.
   */
  view(dt) {
    const core = this._core;
    if (!core) return undefined;
    this._sync(core);
    const now = performance.now();
    const passed = dt ?? (this._drawnAt === undefined ? 0 : (now - this._drawnAt) / 1000);
    this._drawnAt = now;
    // How much of a tick has passed since the latest command.
    let part = 1;
    const rate = this._betweenTicks ? core.tickRate() : undefined;
    if (rate && this._commandAt !== undefined) {
      part = Math.min(1, ((now - this._commandAt) * rate) / 1000);
    }
    const values = core.predictionView(passed, this._smoothing, part);
    return values ? this._object(values) : undefined;
  }

  /**
   * Fixed-timestep accumulator: `dt` seconds passed; `makeCommand()` is called once
   * per whole tick and its command is sent and applied. Returns the ticks run.
   */
  tick(dt, makeCommand) {
    const core = this._core;
    if (!core) return 0;
    const rate = core.tickRate() || 60;
    const step = 1 / rate;
    this._acc = Math.min((this._acc ?? 0) + dt, step * 8);
    let n = 0;
    while (this._acc >= step) {
      this._acc -= step;
      const cmd = makeCommand?.();
      if (cmd !== undefined && cmd !== null) this.command(cmd);
      n++;
    }
    this._alpha = this._acc / step;
    return n;
  }

  /** The state to draw: eased corrections, extrapolated by the sub-tick `alpha`. */
  render(alpha = this._alpha ?? 0) {
    const view = this.view(0);
    if (!view) return view;
    const vel = this._velocity?.(view);
    if (vel) for (const k in vel) if (k in view) view[k] += vel[k] * alpha / (this._room.core.tickRate() || 60);
    return view;
  }

  stop() {
    const core = this._core;
    if (!core) return;
    core.stopPredicting();
    this._room._prediction = undefined;
  }
}

export class Room {
  constructor(name, ws, wasmExports, targetWsUrl = "", options = {}) {
    this.name = name;
    this.roomId = name;
    /** This client's player id (as in the server's `client.sessionId`). */
    this.sessionId = "";
    this.ws = ws;
    this.targetWsUrl = targetWsUrl;
    this.reconnection = { ...DEFAULT_RECONNECTION, ...options.reconnection };
    this._createSocket = options.createSocket ?? ((url) => new WebSocket(url));
    this.core = new WasmBridge(wasmExports || _wasmExports);
    this.core.trackChanges();
    this._collections = new Map();
    this._pendingStateListeners = [];
    this._pendingChildren = new Map();
    this._root = undefined;
    const stateTarget = {
      entities: new EntityCollection(),
      getF32: (eid, field) => this.core.getF32(eid, field),
      getI32: (eid, field) => this.core.getI32(eid, field),
      getStr: (eid, field) => this.core.getStr(eid, field),
      listen: (field, cb, immediate = true) => {
        if (this._root !== undefined) {
          return this._root.listen(field, cb, immediate);
        }
        return this._queueStateListener([], "listen", [field, cb, immediate]);
      },
      onChange: (cb) => {
        if (this._root !== undefined) {
          return this._root.onChange(cb);
        }
        return this._queueStateListener([], "onChange", [cb]);
      },
    };
    this._stateTarget = stateTarget;
    this.state = new Proxy(stateTarget, {
      get: (target, prop) => {
        if (typeof prop === "symbol" || prop === "then") return undefined;
        if (Object.hasOwn(target, prop)) return target[prop];
        if (Object.hasOwn(Object.prototype, prop)) return undefined;
        if (this._root !== undefined) return this._root[prop];
        return this._pendingChild([prop]);
      },
      set: (target, prop, value) => {
        target[prop] = value;
        return true;
      },
      has: (target, prop) => {
        if (typeof prop === "symbol" || prop === "then") return false;
        if (Object.hasOwn(target, prop)) return true;
        if (Object.hasOwn(Object.prototype, prop)) return false;
        return this._root !== undefined && prop in this._root;
      },
      ownKeys: (target) => {
        const keys = new Set(Object.keys(target));
        if (this._root !== undefined) {
          for (const k of Object.keys(this._root)) keys.add(k);
        }
        return [...keys];
      },
      getOwnPropertyDescriptor: (target, prop) => {
        if (Object.hasOwn(target, prop)) return Object.getOwnPropertyDescriptor(target, prop);
        if (this._root !== undefined && Object.hasOwn(this._root, prop)) {
          return Object.getOwnPropertyDescriptor(this._root, prop);
        }
        return undefined;
      },
    });
    this._msgHandlers = new Map();
    this._anyEventListeners = [];
    this._unhandled = [];
    this._stateListeners = [];
    this._timedListeners = [];
    this._leaveListeners = [];
    this._ackListeners = new Listeners();
    /** `{ number, tick }` of the latest command acknowledgement. */
    this.lastCommandAck = undefined;
    this._prediction = undefined;
    this._inputSchema = undefined;
    this._inputCodec = undefined;
    this.input = new Proxy(
      {},
      {
        get: (_target, prop) => {
          if (typeof prop === "symbol" || prop === "then") return undefined;
          if (prop === "decode") {
            return (raw) => (this._inputCodec ? this._inputCodec.decode(raw) : null);
          }
          const codec = this._inputCodec;
          if (codec && Object.hasOwn(codec, prop) && typeof codec[prop] === "function") {
            return (...args) => this._inputCodec[prop](...args);
          }
          return undefined;
        },
        has: (_target, prop) =>
          typeof prop === "string" && !!this._inputCodec && Object.hasOwn(this._inputCodec, prop),
        ownKeys: () => (this._inputCodec ? Object.keys(this._inputCodec) : []),
        getOwnPropertyDescriptor: (_target, prop) =>
          typeof prop === "string" && this._inputCodec && Object.hasOwn(this._inputCodec, prop)
            ? { enumerable: true, configurable: true, value: undefined }
            : undefined,
      }
    );
    this._dropListeners = new Listeners();
    this._reconnectListeners = new Listeners();
    this._joinWaiters = [];
    this._lastAuthError = null;
    this._pings = new Map();
    this._nextNonce = 1;
    this._resyncing = false;
    this._timer = undefined;
    this._clockTimer = undefined;
    this._left = false;
    this._leaveReported = false;
    this._attachSocket(ws);
  }

  /** The token `Client.reconnect` takes while the server holds the seat. */
  get reconnectionToken() {
    return this.targetWsUrl;
  }

  _queueStateListener(path, method, args) {
    const entry = { path, method, args, off: null, cancelled: false };
    this._pendingStateListeners.push(entry);
    return () => {
      entry.cancelled = true;
      if (entry.off) {
        entry.off();
        entry.off = null;
      }
    };
  }

  _pendingChild(path) {
    const key = path.join("\0");
    let cached = this._pendingChildren.get(key);
    if (cached) return cached;
    const proxy = new Proxy(
      {},
      {
        get: (_t, prop) => {
          if (typeof prop === "symbol" || prop === "then") return undefined;
          if (Object.hasOwn(Object.prototype, prop)) return undefined;
          if (prop === "onAdd") {
            return (cb, triggerExisting = true) =>
              this._queueStateListener(path, "onAdd", [cb, triggerExisting]);
          }
          if (prop === "onRemove") {
            return (cb) => this._queueStateListener(path, "onRemove", [cb]);
          }
          if (prop === "onChange") {
            return (cb) => this._queueStateListener(path, "onChange", [cb]);
          }
          if (prop === "listen") {
            return (field, cb, immediate = true) =>
              this._queueStateListener(path, "listen", [field, cb, immediate]);
          }
          return this._pendingChild([...path, prop]);
        },
        has: () => false,
        ownKeys: () => [],
        getOwnPropertyDescriptor: () => undefined,
      }
    );
    this._pendingChildren.set(key, proxy);
    return proxy;
  }

  _flushPendingStateListeners() {
    const root = this._root;
    if (root === undefined || this._pendingStateListeners.length === 0) return;
    const remaining = [];
    for (const entry of this._pendingStateListeners) {
      if (entry.cancelled) continue;
      let target = root;
      for (const seg of entry.path) {
        if (target == null) {
          target = undefined;
          break;
        }
        target = target[seg];
      }
      if (target != null && typeof target[entry.method] === "function") {
        entry.off = target[entry.method](...entry.args);
      } else {
        remaining.push(entry);
      }
    }
    this._pendingStateListeners = remaining;
    if (remaining.length === 0) {
      this._pendingChildren.clear();
    }
  }

  static async create(name, ws, wasmUrlOrBytes) {
    const exports = await loadCygWasm(wasmUrlOrBytes);
    return new Room(name, ws, exports);
  }

  _attachSocket(ws) {
    if (!ws) return;
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev) => {
      const bytes = ev.data instanceof Uint8Array ? ev.data : new Uint8Array(ev.data);
      this.handlePacket(bytes);
    };
    ws.onclose = (ev) => {
      if (ws === this.ws) this._handleClose(ev.code || 1006);
    };
  }

  /** Resolves when the server confirms the seat. */
  _waitForJoin() {
    this.core.sessionStart(this.reconnection, Boolean(this.targetWsUrl));
    const joined = this._nextJoin();
    this._runSession();
    return joined;
  }

  _nextJoin() {
    return new Promise((resolve, reject) => {
      this._joinWaiters.push((error) => (error ? reject(error) : resolve(this)));
    });
  }

  _settleJoin(error) {
    for (const finish of this._joinWaiters.splice(0)) finish(error);
  }

  _handleClose(code) {
    if (this.core.ptr) {
      this.core.sessionClosed(code);
      this._runSession();
    } else if (!this._leaveReported) {
      // The close that follows `leave()`.
      this._reportLeave(code);
    }
  }

  _reportLeave(code) {
    this._leaveReported = true;
    for (const cb of this._leaveListeners) cb(code);
  }

  /**
   * Carry out what the core's session asks for, then wait for its next
   * deadline. The decisions (timeouts, retries, held frames) are all the core's.
   */
  _runSession() {
    let action;
    try {
      // A callback may leave the room, which destroys the core.
      while (this.core.ptr && (action = this.core.sessionAction()) !== null) {
        const { kind, a } = action;
        if (kind === ACTION_OPEN) {
          this._openSocket();
        } else if (kind === ACTION_ABANDON) {
          this._detachSocket();
          this.ws?.close();
        } else if (kind === ACTION_CLOSE) {
          if (this.ws) {
            this.ws.onmessage = null;
            if (a) this.ws.close(CLOSE_CONSENTED);
            else this.ws.close();
          }
        } else if (kind === ACTION_SEND) {
          this.ws.send(action.data);
        } else if (kind === ACTION_JOINED) {
          this._lastAuthError = null;
          this._startClock();
          this._settleJoin();
        } else if (kind === ACTION_RECONNECTED) {
          this._lastAuthError = null;
          this._startClock();
          this._settleJoin();
          this._reconnectListeners.emit();
        } else if (kind === ACTION_DROPPED) {
          this._stopClock();
          this._dropListeners.emit(a);
        } else if (kind === ACTION_ATTEMPT_FAILED) {
          const authErr = this._lastAuthError;
          this._lastAuthError = null;
          if (authErr) {
            const err = new Error(authErr.message);
            err.code = authErr.code;
            this._settleJoin(err);
          } else {
            const reason = a ? `connection closed before joining (${a})` : "join timed out";
            const err = new Error(reason);
            if (a) err.code = a;
            this._settleJoin(err);
          }
        } else if (kind === ACTION_LEFT) {
          this._stopClock();
          this._settleJoin(new Error(`connection closed before joining (${a})`));
          this._reportLeave(a);
        }
      }
    } finally {
      // Also after a callback threw: the session must go on.
      this._armTimer();
    }
  }

  _armTimer() {
    clearTimeout(this._timer);
    this._timer = undefined;
    if (!this.core.ptr) return;
    const delay = this.core.sessionDelay();
    if (delay === null) return;
    this._timer = setTimeout(() => {
      if (!this.core.ptr) return;
      this.core.sessionTick();
      this._runSession();
    }, delay);
  }

  /** Keep the core's estimate of the server's clock fed while seated. */
  _startClock() {
    this._stopClock();
    const poll = () => {
      if (!this.core.ptr || !this.ws) return;
      if (this.ws.readyState !== undefined && this.ws.readyState !== 1) return;
      const ping = this.core.clockPing(performance.now());
      if (ping) this.ws.send(ping);
      const again = this.core.resendCommands(performance.now());
      if (again) this.ws.send(again);
    };
    this._clockTimer = setInterval(poll, CLOCK_POLL_MS);
    poll();
  }

  _stopClock() {
    clearInterval(this._clockTimer);
    this._clockTimer = undefined;
  }

  /**
   * The server's clock in milliseconds, estimated from pings; undefined until the
   * first answer. It advances steadily and is comparable with `stateTime`.
   */
  get serverTime() {
    return this.core.ptr ? this.core.serverTime(performance.now()) : undefined;
  }

  /** The server's ticks a second, told when the seat was given. */
  get tickRate() {
    return this.core.ptr ? this.core.tickRate() : undefined;
  }

  /** The round trip behind the estimate, in milliseconds. */
  get clockRoundTrip() {
    return this.core.ptr ? this.core.clockRoundTrip() : undefined;
  }

  /** `{ tick, serverTime }` of the newest synced state received. */
  get stateTime() {
    return this.core.ptr ? this.core.stateTime() : undefined;
  }

  /**
   * Smooth synced numbers, so that remote objects move evenly between updates.
   * `fields` is a field name, a list of names, or an object whose values are
   * `{ angle: "degrees" | "radians" | fullTurn, snap }` (or `true`). `snap` shows
   * a larger change at once. `delay` is how far behind the server to draw, in
   * milliseconds (100); `extrapolate` how long to keep a late field moving (100).
   * The server is told the delay, for lag compensation.
   */
  interpolate(fields, { delay = 100, extrapolate = 100, curved = false } = {}) {
    if (!this.core.ptr) return;
    this.core.setInterpolation(delay, extrapolate);
    this.core.setCurved(curved);
    for (const { name, angle, snap } of fieldRules(fields)) {
      this.core.interpolate(name, angle, snap);
    }
  }

  /**
   * Predict the player's own entity: commands take effect at once, and the
   * server's corrections are eased in. `fields` as in `interpolate`, all numbers.
   * `step(state, command)` moves `state` (`{ field: number }`) by one command, as
   * the room's `onCommand` does, using nothing else; `command` is its bytes.
   * `smoothing` is how fast corrections fade, per second (`0`: at once). A room
   * predicts one entity; calling again replaces it.
   */
  predict(entity, fields, step, { smoothing = 12, betweenTicks = false, _world } = {}) {
    // `predict(room.state.players, room.selfId, { step, fields })`
    if (entity instanceof Map || Array.isArray(entity)) {
      const o = step ?? {};
      const self = entity instanceof Map ? entity.get(fields) : entity[fields];
      if (!self) throw new Error("predict: the collection has no entry for selfId");
      if (typeof o.step !== "function" || !o.fields) {
        throw new Error("predict(collection, selfId) needs options { fields, step }");
      }
      const p = this.predict(self, o.fields, o.step, o);
      p._velocity = o.velocity;
      return p;
    }
    const id = typeof entity === "number" ? entity : entity?.id;
    if (id === undefined) throw new Error("predict needs an entity");
    const rules = fieldRules(fields);
    if (rules.length === 0 || rules.length > 32) throw new Error("predict 1 to 32 fields");
    this.core.predict(id, rules);
    const names = rules.map((r) => r.name);
    this._prediction = new Prediction(this, names, step, smoothing, betweenTicks, _world);
    this._prediction._entity = id;
    return this._prediction;
  }

  /**
   * Predict the player's own entity using a shared Rust `#[predict_step]` WASM
   * module. Reads `cyg_fields()` from the module unless `options.fields` is given.
   */
  async predictWasm(entity, wasmUrlOrBytes, options = {}) {
    const id = typeof entity === "number" ? entity : entity?.id;
    if (id === undefined) throw new Error("predictWasm needs an entity");
    let source = wasmUrlOrBytes;
    let opts = options ?? {};
    if (
      Array.isArray(wasmUrlOrBytes) &&
      options !== undefined &&
      (typeof options === "string" ||
        options instanceof URL ||
        options instanceof Uint8Array ||
        options instanceof ArrayBuffer ||
        options instanceof WebAssembly.Module ||
        options instanceof WebAssembly.Instance)
    ) {
      source = options;
      opts = { fields: wasmUrlOrBytes };
    }
    let instance;
    if (source instanceof WebAssembly.Instance) {
      instance = source;
    } else if (source instanceof WebAssembly.Module) {
      instance = await WebAssembly.instantiate(source, stubImports(source, { trap: opts.trapImports }));
    } else {
      let bytes = source;
      if (typeof source === "string" || source instanceof URL) {
        const resp = await fetch(source);
        if (!resp.ok) throw new Error(`failed to fetch predict wasm (${resp.status})`);
        bytes = await resp.arrayBuffer();
      }
      instance = await instantiateGameWasm(bytes, {
        digest: opts.digest,
        trap: opts.trapImports,
      });
    }
    const exports = instance.exports;
    const memory = exports.memory;
    const valsBuf = exports.cyg_vals_buf;
    const cmdBuf = exports.cyg_cmd_buf;
    const predictStep = exports.cyg_predict_step;
    if (
      !memory ||
      typeof valsBuf !== "function" ||
      typeof cmdBuf !== "function" ||
      typeof predictStep !== "function"
    ) {
      throw new Error(
        "predictWasm module must export memory, cyg_vals_buf, cyg_cmd_buf, and cyg_predict_step"
      );
    }
    const fields = opts.fields ?? readWasmFields(exports);
    if (!fields || (Array.isArray(fields) && fields.length === 0)) {
      throw new Error("predictWasm requires cyg_fields() export or options.fields");
    }
    const names = fieldRules(fields).map((r) => r.name);
    const worldBuf = exports.cyg_world_buf;
    const stepWorld = exports.cyg_predict_step_world;
    const wantsWorld = typeof worldBuf === "function" && typeof stepWorld === "function";
    let world;
    if (wantsWorld) {
      if (typeof opts.world !== "function") {
        throw new Error(
          "this predict module takes a world: pass options.world = (ctx) => snapshot"
        );
      }
      const version = exports.cyg_world_schema_version?.() >>> 0;
      if (opts.worldVersion !== undefined && opts.worldVersion !== version) {
        throw new Error(
          `world schema version ${version} does not match options.worldVersion ${opts.worldVersion}`
        );
      }
      let schema;
      if (typeof exports.cyg_world_schema_ptr === "function") {
        const ptr = exports.cyg_world_schema_ptr() >>> 0;
        const len = exports.cyg_world_schema_len() >>> 0;
        schema = JSON.parse(textDecoder.decode(new Uint8Array(memory.buffer, ptr, len)));
      }
      world = {
        get: opts.world,
        encode: (snapshot) => encodeWorld(schema, snapshot),
      };
    } else if (opts.world !== undefined && !this._warnedWorld) {
      this._warnedWorld = true;
      console.warn("predictWasm: this module has no cyg_world_buf; options.world is ignored");
    }
    const step = (state, command, worldBytes) => {
      const vlen = names.length;
      const cmdBytes = command instanceof Uint8Array ? command : new Uint8Array(command || 0);
      const clen = cmdBytes.length;
      const vptr = valsBuf(vlen) >>> 0;
      const cptr = cmdBuf(clen) >>> 0;
      // A world-aware step with no stored world (a reconnect dropped it) runs the
      // module's 2-argument entry, which skips the step unless an empty world is ok.
      const useWorld = wantsWorld && worldBytes !== undefined;
      const wlen = useWorld ? worldBytes.length : 0;
      const wptr = useWorld ? worldBuf(wlen) >>> 0 : 0;
      if (wantsWorld && !useWorld) {
        this.lastPredictError = new Error("predict world missing for a replayed command");
      }
      const f32 = new Float32Array(memory.buffer, vptr, vlen);
      for (let i = 0; i < vlen; i++) f32[i] = state[names[i]] ?? 0;
      if (clen > 0) {
        new Uint8Array(memory.buffer, cptr, clen).set(cmdBytes);
      }
      if (wlen > 0) {
        new Uint8Array(memory.buffer, wptr, wlen).set(worldBytes);
      }
      try {
        if (useWorld) stepWorld(vlen, clen, wlen, id);
        else predictStep(vlen, clen, id);
      } catch (err) {
        // A trapping step must not wedge reconciliation: keep the state as is.
        this.lastPredictError = err;
        return { ...state };
      }
      const out = new Float32Array(memory.buffer, vptr, vlen);
      const next = {};
      for (let i = 0; i < vlen; i++) next[names[i]] = out[i];
      return next;
    };
    return this.predict(entity, fields, step, { ...opts, _world: world });
  }

  spawnPredict({ kind = 0, token = 0, pos = [0, 0, 0], vel = [0, 0, 0] } = {}) {
    return this.core.spawnPredict(kind, token, pos, vel);
  }

  confirmSpawn(serverEntityId, { kind = -1, token, serverBornMs = -1 } = {}) {
    return token !== undefined
      ? this.core.confirmSpawnToken(token, serverEntityId, serverBornMs)
      : this.core.confirmSpawnFifo(kind, serverEntityId, serverBornMs);
  }

  tickSpawns(dtSec, nowMs = performance.now()) {
    this.core.tickSpawns(nowMs, dtSec);
  }

  spawnPos(localId) {
    return this.core.spawnPos(localId);
  }

  spawnServerId(localId) {
    return this.core.spawnServerId(localId);
  }

  predictEvent(channelId, { key = 0, simBorn = true, graceTicks = 0 } = {}) {
    return this.core.predictEvent(channelId, key, simBorn, graceTicks);
  }

  confirmEvent(channelId, key) {
    return this.core.confirmEvent(channelId, key);
  }

  rejectEvent(channelId, key = 0) {
    return this.core.rejectEvent(channelId, key);
  }

  tickPredictedEvents(nowMs = performance.now()) {
    this.core.tickPredictedEvents(nowMs);
  }

  hasPredictedEvent(channelId, key = 0) {
    return this.core.hasPredictedEvent(channelId, key);
  }

  driftStatus(tolerance = 0) {
    const code = this.core.driftStatus(tolerance);
    return code === 2 ? "diverging" : code === 1 ? "jitter" : "matched";
  }

  driftMetrics() {
    return this.core.driftMetrics();
  }

  reckon(entity, field, time = this.renderTime, maxExtrapMs = 100) {
    if (!this.core.ptr) return undefined;
    const id = typeof entity === "number" ? entity : entity?.id;
    if (id === undefined) return undefined;
    return this.core.reckon(id, field, time ?? Number.MAX_VALUE, maxExtrapMs);
  }

  simBind(entity, field, { angle = 0, snap = 0 } = {}) {
    const id = typeof entity === "number" ? entity : entity?.id;
    if (id === undefined) return false;
    return this.core.simBind(id, field, angle, snap);
  }

  simClear() {
    this.core.simClear();
  }

  simView(dt = 0.016, rate = 12) {
    return this.core.simView(dt, rate);
  }

  simServer() {
    return this.core.simServer();
  }

  simCorrect(values) {
    this.core.simCorrect(values);
  }

  simAdvance(values) {
    this.core.simAdvance(values);
  }

  /**
   * The server time to draw this frame; read it once per frame and pass it to
   * `sample`. Undefined until the server's clock is known.
   */
  get renderTime() {
    return this.core.ptr ? this.core.renderTime(performance.now()) : undefined;
  }

  /**
   * A numeric field of an entity (or its id) as it should be drawn at `time`.
   * Without a time or history this is the current value.
   */
  sample(entity, field, time = this.renderTime) {
    if (!this.core.ptr) return undefined;
    const id = typeof entity === "number" ? entity : entity?.id;
    if (id === undefined) return undefined;
    return this.core.sample(id, field, time ?? Number.MAX_VALUE);
  }

  /** A new connection for a reconnection attempt; the state arrives again. */
  _openSocket() {
    this._resyncing = true;
    // This connection's end has not been reported yet.
    this._leaveReported = false;
    try {
      this.ws = this._createSocket(this.targetWsUrl);
    } catch {
      this.core.sessionClosed(1006);
      return;
    }
    this._attachSocket(this.ws);
  }

  _detachSocket() {
    if (!this.ws) return;
    this.ws.onmessage = null;
    this.ws.onclose = null;
  }

  /** Handle messages of `type`, including any that arrived before this call. */
  onMessage(type, cb) {
    this._msgHandlers.set(type, cb);
    const early = this._unhandled.filter((m) => m.name === type);
    if (early.length > 0) {
      this._unhandled = this._unhandled.filter((m) => m.name !== type);
      for (const m of early) cb(decodeMessageValue(m.data), m.data);
    }
    return () => this._msgHandlers.delete(type);
  }

  /** Subscribe to a `#[derive(CygMessage)]` event variant by name. */
  onEvent(name, cb) {
    return this.onMessage(name, (val) => cb(val));
  }

  /** Subscribe to all `#[derive(CygMessage)]` events as `{ type, ...fields }`. */
  onAnyEvent(cb) {
    this._anyEventListeners.push(cb);
    return () => {
      this._anyEventListeners = this._anyEventListeners.filter((f) => f !== cb);
    };
  }

  onStateChange(cb) {
    this._stateListeners.push(cb);
    return () => {
      this._stateListeners = this._stateListeners.filter((f) => f !== cb);
    };
  }

  onTimedState(cb) {
    this._timedListeners.push(cb);
    return () => {
      this._timedListeners = this._timedListeners.filter((f) => f !== cb);
    };
  }

  onLeave(cb) {
    this._leaveListeners.push(cb);
    return () => {
      this._leaveListeners = this._leaveListeners.filter((f) => f !== cb);
    };
  }

  /** The connection was lost; reconnection attempts follow. */
  onDrop(cb) {
    return this._dropListeners.add(cb);
  }

  onReconnect(cb) {
    return this._reconnectListeners.add(cb);
  }

  _transmit(frame) {
    if (this.core.ptr && this.core.sessionHold(frame)) return;
    this.ws.send(frame);
  }

  send(type, data) {
    this._transmit(this.core.encodeMsg(type, encodePayload(data)));
  }

  /** Send a byte-by-byte synced enum message encoded via `defineMessage` / `defineInput`. */
  sendEnum(bytes) {
    const body = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || 0);
    this._transmit(this.core.encodeMsg("__bin", body));
  }

  /** Subscribe to byte-by-byte synced enum messages from the server. */
  onEnum(codecOrCb, maybeCb) {
    const cb = typeof codecOrCb === "function" ? codecOrCb : maybeCb;
    const decoder =
      typeof codecOrCb === "function"
        ? null
        : typeof codecOrCb?.decode === "function"
          ? codecOrCb
          : defineMessage(codecOrCb);
    return this.onMessage("__bin", (_decoded, raw) => {
      const d = decoder ?? this._msgCodec;
      const msg = d ? d.decode(raw) : null;
      if (msg) cb(msg);
    });
  }

  /**
   * Typed input sender: stamps a monotonic sequence, keeps unacked inputs and
   * piggybacks the last `redundancy` ones with each send. `encode(value)` -> bytes.
   */
  inputSender(encode = (v) => encodePayload(v), { redundancy = 3 } = {}) {
    const room = this;
    return {
      seq: 0,
      pending: [],
      send(value) {
        const seq = ++this.seq;
        this.pending.push({ seq, bytes: encode(value) });
        this.ack(room.lastCommandAck?.number ?? 0);
        const recent = this.pending.slice(-redundancy);
        const parts = [];
        for (const { seq: s, bytes } of recent) {
          parts.push(new Uint8Array([s & 255, (s >>> 8) & 255, (s >>> 16) & 255, (s >>> 24) & 255, bytes.length]), bytes);
        }
        const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
        let o = 0;
        for (const p of parts) { out.set(p, o); o += p.length; }
        room.sendInput(out);
        return seq;
      },
      /** Drop inputs the server acknowledged. */
      ack(seq) {
        this.pending = this.pending.filter((i) => i.seq > seq);
      },
    };
  }

  sendInput(bytes, reliable = false, tick = 0) {
    const body = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || 0);
    this._transmit(this.core.encodeInput(body, reliable, tick));
  }

  /**
   * What the player does in this client tick: bytes, a string, or a value sent as
   * JSON, at most 128 bytes. Call it once per tick at the server's tick rate. The
   * room gets it in `onCommand`; lost packets are covered by the next ones.
   * Returns the command's number, or undefined while not connected.
   */
  sendCommand(data) {
    if (!this.core.ptr || !this.ws) return undefined;
    // Held until reconnected, it could only arrive too late.
    if (this.core.sessionHolding()) return undefined;
    if (this.ws.readyState !== undefined && this.ws.readyState !== 1) return undefined;
    const body = encodePayload(data);
    if (body.byteLength > MAX_COMMAND_BYTES) {
      throw new Error(`a command is at most ${MAX_COMMAND_BYTES} bytes`);
    }
    const frame = this.core.command(body);
    if (!frame) return undefined;
    this.ws.send(frame);
    return this.core.lastCommand();
  }

  /** Commands the server has not acknowledged, oldest first: `{ number, data }`. */
  get pendingCommands() {
    return this.core.ptr ? this.core.pendingCommands() : [];
  }

  /**
   * `cb(number, tick)`: the state of that server tick, already applied, reflects
   * the commands up to `number`.
   */
  onCommandAck(cb) {
    return this._ackListeners.add(cb);
  }

  /** Measure the round trip; `cb` receives milliseconds. */
  ping(cb) {
    if (this.ws.readyState !== undefined && this.ws.readyState !== 1) return;
    const nonce = this._nextNonce++;
    this._pings.set(nonce, { cb, sent: performance.now() });
    // Unanswered probes must not accumulate.
    if (this._pings.size > 32) this._pings.delete(this._pings.keys().next().value);
    this.ws.send(this.core.encodePing(nonce));
  }

  predictInput(seq, dx, dy, dz = 0, dt = 1 / 60) {
    this.core.predictInput(seq, dx, dy, dz, dt);
  }

  stepVisual(dt, decayRate = 12.0) {
    return this.core.stepVisual(dt, decayRate);
  }

  pushRemoteSnapshot(entityId, serverMs, x, y, z = 0) {
    this.core.interpPush(entityId, serverMs, x, y, z);
  }

  sampleRemote(entityId, renderMs) {
    return this.core.interpSample(entityId, renderMs);
  }

  /**
   * Apply what changed in the client core to the JavaScript views, then notify:
   * removals first, then new entities, then everything else.
   */
  _applyChanges() {
    const reader = this.core.takeChanges();
    if (!reader) return;
    const entities = this.state.entities;
    const removals = [];
    const events = [];
    const added = new Set();
    const changed = new Set();
    /** Array -> first index appended by this batch. */
    const appended = new Map();
    const queue = (event) => event && events.push(event);
    const value = () => {
      const typed = reader.value();
      if (!typed) return undefined;
      if (typed.kind !== KIND_REF) return typed.value;
      return entities.get(typed.value) ?? this._collections.get(typed.value);
    };

    for (let count = reader.u32(); count > 0; count--) {
      const record = reader.u8();
      const id = reader.i32();
      if (record === CHANGE_GONE) {
        const entity = entities.get(id);
        if (entity) {
          if (this._root === entity) this._root = undefined;
          entities.delete(id);
          removals.push(entities._remove.defer(entity, id));
          continue;
        }
        const collection = this._collections.get(id);
        this._collections.delete(id);
        if (collection instanceof MapView) {
          for (const [key, item] of [...collection]) {
            collection.delete(key);
            removals.push(collection._remove.defer(item, key));
          }
        } else if (collection) {
          while (collection.length > 0) {
            const item = collection.pop();
            removals.push(collection._remove.defer(item, collection.length));
          }
        }
      } else if (record === CHANGE_NEW) {
        const node = reader.u8();
        if (node === NODE_ENTITY) {
          const view = new EntityView(id);
          entities.set(id, view);
          added.add(view);
        } else {
          this._collections.set(id, node === NODE_MAP ? new MapView() : new ArrayView());
        }
      } else if (record === CHANGE_FIELD) {
        const view = entities.get(id);
        const name = reader.text();
        const next = value();
        const previous = view[name];
        if (previous === next) continue;
        if (next === undefined) delete view[name];
        else view[name] = next;
        if (!added.has(view)) changed.add(view);
        queue(view._deferField(name, next, previous));
      } else if (record === CHANGE_MAP_ENTRY) {
        const map = this._collections.get(id);
        const key = reader.text();
        const next = value();
        const previous = map.get(key);
        if (next === undefined) {
          if (map.delete(key)) queue(map._remove.defer(previous, key));
        } else if (!map.has(key)) {
          map.set(key, next);
          queue(map._add.defer(next, key));
        } else if (previous !== next) {
          map.set(key, next);
          queue(map._change.defer(next, key));
        }
      } else if (record === CHANGE_ARRAY_LEN) {
        const array = this._collections.get(id);
        const length = reader.u32();
        while (array.length > length) {
          const item = array.pop();
          queue(array._remove.defer(item, array.length));
        }
        if (array.length < length) {
          appended.set(array, array.length);
          while (array.length < length) array.push(undefined);
        }
      } else if (record === CHANGE_ARRAY_ENTRY) {
        const array = this._collections.get(id);
        const index = reader.u32();
        const next = value();
        if (array[index] === next) continue;
        array[index] = next;
        // Appended elements are announced once, as additions.
        if (!(index >= appended.get(array))) queue(array._change.defer(next, index));
      } else if (record === CHANGE_ROOT) {
        this._root = entities.get(id);
      }
    }

    for (const [array, first] of appended) {
      for (let i = first; i < array.length; i++) queue(array._add.defer(array[i], i));
    }
    // Capture every audience before the first callback runs.
    const additions = [...added].map((view) => entities._add.defer(view, view.id));
    for (const view of changed) queue(view._deferChange());
    for (const event of removals) event();
    for (const event of additions) event();
    for (const event of events) event();
    this._flushPendingStateListeners();
  }

  /** The snapshot after a (re)connection is complete: apply and announce it. */
  _finishResync() {
    if (!this._resyncing) return;
    this._resyncing = false;
    this._applyChanges();
    for (const cb of this._stateListeners) cb(this.state);
  }

  handlePacket(bytes) {
    if (!bytes || bytes.length === 0 || !this.core.ptr) return;
    this.core.setTime(performance.now());
    this.core.feedPacket(bytes);
    let ev;
    while (this.core.ptr && (ev = this.core.popEvent()) !== null) {
      if (ev.kind === EVENT_SCHEMA_READY) {
        // Field names that were missing are known now.
        this._applyChanges();
      } else if (ev.kind === EVENT_STATE_UPDATED) {
        // The core stays silent until a snapshot is complete.
        if (this._resyncing) continue;
        this._applyChanges();
        for (const cb of this._stateListeners) cb(this.state);
      } else if (ev.kind === EVENT_SYNC_END) {
        this._finishResync();
      } else if (ev.kind === EVENT_JOINED) {
        this.sessionId = String(ev.a);
        this._finishResync();
      } else if (ev.kind === EVENT_AUTH_ERROR) {
        this._lastAuthError = {
          code: ev.a | 0,
          message: textDecoder.decode(ev.data),
        };
      } else if (ev.kind === EVENT_COMMAND_ACK) {
        this.lastCommandAck = { number: ev.a, tick: ev.b };
        this._ackListeners.emit(ev.a, ev.b);
      } else if (ev.kind === EVENT_PONG) {
        const probe = this._pings.get(ev.a);
        if (probe) {
          this._pings.delete(ev.a);
          probe.cb(performance.now() - probe.sent);
        }
      } else if (ev.kind === EVENT_MESSAGE) {
        if (ev.name === "__bin_schema") {
          const schema = decodeMessageValue(ev.data);
          if (Array.isArray(schema)) {
            this._msgCodec = defineMessage(schema);
            const sender = { decode: this._msgCodec.decode };
            for (const [variant] of schema) {
              sender[variant] = (args) => this.sendEnum(this._msgCodec[variant](args));
            }
            this.msg = sender;
          }
          continue;
        }
        if (ev.name === "__input_schema") {
          const schema = decodeMessageValue(ev.data);
          if (Array.isArray(schema)) {
            this._inputSchema = schema;
            this._inputCodec = defineMessage(schema);
          }
          continue;
        }
        const decoded = decodeMessageValue(ev.data);
        if (this._anyEventListeners.length > 0) {
          const obj =
            decoded && typeof decoded === "object" && !(decoded instanceof Uint8Array)
              ? { type: ev.name, ...decoded }
              : { type: ev.name, value: decoded };
          for (const listener of this._anyEventListeners) listener(obj);
        }
        const cb = this._msgHandlers.get(ev.name);
        if (cb) {
          cb(decoded, ev.data);
        } else if (this._anyEventListeners.length === 0) {
          // Messages sent while joining precede the caller's handlers.
          this._unhandled.push({ name: ev.name, data: ev.data });
          if (this._unhandled.length > MAX_UNHANDLED_MESSAGES) this._unhandled.shift();
        }
      } else if (ev.kind === EVENT_TIMED) {
        for (const cb of this._timedListeners) cb(ev.a, ev.b, ev.data);
      }
    }
    this._runSession();
  }

  /** Resume the held seat over a new connection, keeping state objects. */
  async reconnect() {
    if (!this.targetWsUrl) {
      throw new Error("no WebSocket URL recorded for reconnect");
    }
    if (!this.core.ptr || !this.core.sessionReconnect()) {
      throw new Error("the room was left");
    }
    const joined = this._nextJoin();
    this._runSession();
    return joined;
  }

  /** Leave the room. A consented leave frees the seat at once. */
  leave(consented = true) {
    if (this._left || !this.core.ptr) return;
    this._left = true;
    this.core.sessionLeave(consented);
    this._runSession();
    clearTimeout(this._timer);
    this._stopClock();
    this.core.destroy();
  }
}

let _matchmaker = null;

/** The core's stateless matchmaking functions; needs the wasm module loaded. */
function matchmaker() {
  if (!_wasmExports) throw new Error("await loadCygWasm() first");
  return (_matchmaker ??= new WasmBridge(_wasmExports));
}

/**
 * WebSocket URL for a matchmaking seat reservation: its port, room path and token.
 * Needs the wasm module: `await loadCygWasm()` first (a `Client` does this itself).
 */
export function seatWsUrl(baseWsUrl, seat) {
  if (!seat || !(seat.wsPort || seat.wsPath)) return baseWsUrl;
  const url = matchmaker().matchmake(
    "cyg_client_seat_url",
    baseWsUrl,
    Number(seat.wsPort) || 0,
    seat.wsPath ?? "",
    seat.seatToken ?? ""
  );
  if (url === null) throw new Error(`invalid seat reservation for ${baseWsUrl}`);
  return url;
}

export class Client {
  /**
   * @param options `reconnection` tunes automatic reconnection; `createSocket`
   * replaces the global `WebSocket`.
   */
  constructor(url, wasmUrlOrBytes, options = {}) {
    this.httpUrl = url.replace(/\/$/, "");
    this.wsUrl = this.httpUrl.replace(/^http/, "ws");
    this.wasmUrlOrBytes = wasmUrlOrBytes;
    this.options = options;
    /** Set `auth.token` to the JWT of your login service. */
    this.auth = { token: null };
    this._wsPort = undefined;
  }

  async _request(path, init = {}) {
    const headers = { ...init.headers };
    if (this.auth.token) headers.authorization = `Bearer ${this.auth.token}`;
    const res = await fetch(`${this.httpUrl}${path}`, { ...init, headers });
    if (!res.ok) {
      const error = new Error(`matchmake failed (${res.status}): ${await res.text()}`);
      error.status = res.status;
      throw error;
    }
    return res.json();
  }

  async _matchmake(method, name, options) {
    if (!this.httpUrl.startsWith("http")) {
      return this._connect(this.wsUrl, name);
    }
    await loadCygWasm(this.wasmUrlOrBytes);
    const path = matchmaker().matchmake("cyg_client_matchmake_path", method, String(name));
    const seat = await this._request(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(options ?? {}),
    });
    return this.consumeSeatReservation(seat);
  }

  joinOrCreate(roomName, options) {
    return this._matchmake("joinOrCreate", roomName, options);
  }

  create(roomName, options) {
    return this._matchmake("create", roomName, options);
  }

  join(roomName, options) {
    return this._matchmake("join", roomName, options);
  }

  joinById(roomId, options) {
    return this._matchmake("joinById", roomId, options);
  }

  /** Public rooms, optionally of one type. */
  async getAvailableRooms(type) {
    await loadCygWasm(this.wasmUrlOrBytes);
    return this._request(matchmaker().matchmake("cyg_client_rooms_path", type ?? ""));
  }

  /** Connect with a reservation from matchmaking or a `match_ready` message. */
  async consumeSeatReservation(seat) {
    await loadCygWasm(this.wasmUrlOrBytes);
    if (seat.wsPort) this._wsPort = seat.wsPort;
    const url = seatWsUrl(this.wsUrl, { ...seat, wsPort: seat.wsPort ?? this._wsPort });
    return this._connect(url, seat.roomId ?? seat.room);
  }

  /** Resume a held seat with a saved `room.reconnectionToken`. */
  async reconnect(reconnectionToken) {
    await loadCygWasm(this.wasmUrlOrBytes);
    const roomId = matchmaker().matchmake(
      "cyg_client_reconnect_room_id",
      String(reconnectionToken)
    );
    if (roomId === null) throw new Error("invalid reconnection token");
    return this._connect(reconnectionToken, roomId);
  }

  async _connect(url, roomId) {
    const wasmExports = await loadCygWasm(this.wasmUrlOrBytes);
    const createSocket = this.options.createSocket ?? ((target) => new WebSocket(target));
    const ws = createSocket(url);
    const room = new Room(roomId, ws, wasmExports, url, this.options);
    try {
      await room._waitForJoin();
    } catch (error) {
      room.leave(false);
      throw error;
    }
    return room;
  }
}

/**
 * Build typed compact-binary constructors + decoder matching `#[derive(CygInput)]` and `#[derive(CygMessage)]`.
 * Accepts either `{ Move: [["dx", "f32"], ["dy", "f32"]], Jump: [] }` or `schema_json()` array `[["Move", ...]]`.
 */

/**
 * Append one field as `#[derive(CygMessage)]` writes it: scalars little-endian,
 * `string` as a `u8` length (<= 255 bytes) and bytes, `vec:T` as a `u16` count
 * (at most 65535) then each `T`.
 */
function encodeWireField(ty, v, w) {
  if (ty.startsWith("vec:")) {
    const inner = ty.slice(4);
    const list = Array.isArray(v) ? v : Array.from(v ?? []);
    const count = Math.min(list.length, 0xffff);
    w.count16(count);
    for (let i = 0; i < count; i++) encodeWireField(inner, list[i], w);
  } else if (ty === "i8" || ty === "u8") {
    w.u8(v & 0xff);
  } else if (SCALARS[ty]) {
    w.scalar(ty, v);
  } else if (ty === "vec2") {
    w.scalar("f32", v?.x ?? 0);
    w.scalar("f32", v?.y ?? 0);
  } else if (ty === "vec3") {
    w.scalar("f32", v?.x ?? 0);
    w.scalar("f32", v?.y ?? 0);
    w.scalar("f32", v?.z ?? 0);
  } else if (ty === "string") {
    w.text8(v);
  } else {
    throw new Error(`unsupported CygMessage/CygInput field type: ${ty}`);
  }
}

/** `[value, nextOffset]` of one field at `off`, or `null` if truncated or malformed. */
function decodeWireField(ty, u8, dv, off, td) {
  if (ty.startsWith("vec:")) {
    const inner = ty.slice(4);
    if (off + 2 > u8.length) return null;
    const count = dv.getUint16(off, true);
    off += 2;
    // A count the remaining bytes cannot hold is malformed (no huge allocation).
    const size = WIRE_SCALAR_SIZE[inner] ?? 1;
    if (off + count * size > u8.length) return null;
    const list = [];
    for (let i = 0; i < count; i++) {
      const read = decodeWireField(inner, u8, dv, off, td);
      if (read === null) return null;
      list.push(read[0]);
      off = read[1];
    }
    return [list, off];
  }
  const fin = (n) => (Number.isFinite(n) ? n : 0);
  const size = WIRE_SCALAR_SIZE[ty];
  if (size !== undefined && off + size > u8.length) return null;
  const sc = SCALARS[ty];
  if (sc) {
    if (ty === "bool") return [u8[off] !== 0, off + 1];
    const raw = dv[sc.get](off, true);
    return [sc.big ? Number(raw) : sc.float ? fin(raw) : raw, off + sc.size];
  }
  switch (ty) {
    case "vec2":
      return [{ x: fin(dv.getFloat32(off, true)), y: fin(dv.getFloat32(off + 4, true)) }, off + 8];
    case "vec3":
      return [
        {
          x: fin(dv.getFloat32(off, true)),
          y: fin(dv.getFloat32(off + 4, true)),
          z: fin(dv.getFloat32(off + 8, true)),
        },
        off + 12,
      ];
    case "string": {
      if (off + 1 > u8.length) return null;
      const len = u8[off];
      off += 1;
      if (off + len > u8.length) return null;
      try {
        return [td.decode(u8.subarray(off, off + len)), off + len];
      } catch {
        return null; // invalid UTF-8: Rust decode_bin returns None too
      }
    }
    default:
      return null;
  }
}

export function defineMessage(spec) {
  const entries = Array.isArray(spec) ? spec : Object.entries(spec);
  const out = {};
  const td = new TextDecoder("utf-8", { fatal: true });

  entries.forEach(([variant, fields], tag) => {
    out[variant] = (...rawArgs) => {
      let args;
      if (rawArgs.length === 0) {
        args = {};
      } else if (
        rawArgs.length === 1 &&
        rawArgs[0] !== null &&
        typeof rawArgs[0] === "object" &&
        !Array.isArray(rawArgs[0])
      ) {
        const first = rawArgs[0];
        if (fields.length === 1) {
          const [fname, ftype] = fields[0];
          if (fname in first) {
            args = first;
          } else if ((ftype === "vec2" || ftype === "vec3") && ("x" in first || "y" in first)) {
            args = { [fname]: first };
          } else {
            args = first;
          }
        } else {
          args = first;
        }
      } else {
        args = {};
        for (let i = 0; i < fields.length; i++) {
          if (i < rawArgs.length) args[fields[i][0]] = rawArgs[i];
        }
      }
      const w = new Writer(16);
      w.u8(tag);
      for (const [name, ty] of fields) {
        encodeWireField(ty, args[name] ?? (ty.startsWith("vec:") ? [] : 0), w);
      }
      return w.finish();
    };
  });

  out.decode = (raw) => {
    const u8 = raw instanceof Uint8Array ? raw : new Uint8Array(raw || 0);
    if (u8.length < 1) return null;
    const tag = u8[0];
    const entry = entries[tag];
    if (!entry) return null;
    const [variant, fields] = entry;
    const dv = new DataView(u8.buffer, u8.byteOffset, u8.byteLength);
    let off = 1;
    const obj = { type: variant };
    for (const [name, ty] of fields) {
      const read = decodeWireField(ty, u8, dv, off, td);
      if (read === null) return null;
      obj[name] = read[0];
      off = read[1];
    }
    return obj;
  };

  return out;
}

export function defineInput(spec) {
  return defineMessage(spec);
}
