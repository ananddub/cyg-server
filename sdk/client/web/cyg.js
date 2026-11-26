// CYG Browser / Web Client SDK backed by shared `cyg_client.wasm` core.
// Colyseus-style `room.state.entities`, `onAdd`/`onRemove`/`onChange`, `onMessage`, and `reconnect()`.

const EVENT_NONE = 0;
const EVENT_SCHEMA_READY = 1;
const EVENT_STATE_UPDATED = 2;
const EVENT_ENTITY_REMOVED = 3;
const EVENT_MESSAGE = 4;
const EVENT_TIMED = 5;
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

class WasmBridge {
  constructor(exports) {
    this.w = exports;
    this.ptr = exports.cyg_client_new();
    this.caps = { in: 0, out: 0, name: 0, ids: 0 };
    this._ensure("in", 4096);
    this._ensure("out", 4096);
    this._ensure("name", 256);
    this._ensure("ids", 1024 * 4);
    this.metaPtr = exports.cyg_client_alloc(32);
  }

  _memU8() {
    return new Uint8Array(this.w.memory.buffer);
  }

  _memDV() {
    return new DataView(this.w.memory.buffer);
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

  destroy() {
    if (this.ptr) {
      this.w.cyg_client_free(this.ptr);
      this.ptr = 0;
    }
  }
}

class EntityView {
  constructor(id) {
    this.id = id;
    this._changeListeners = [];
  }

  onChange(cb) {
    this._changeListeners.push(cb);
    return () => {
      this._changeListeners = this._changeListeners.filter((f) => f !== cb);
    };
  }

  _emitChange() {
    for (const cb of this._changeListeners) cb(this);
  }
}

class EntityCollection extends Map {
  constructor() {
    super();
    this._addListeners = [];
    this._removeListeners = [];
  }

  onAdd(cb, triggerExisting = true) {
    this._addListeners.push(cb);
    if (triggerExisting) {
      for (const [id, ent] of this.entries()) cb(ent, id);
    }
    return () => {
      this._addListeners = this._addListeners.filter((f) => f !== cb);
    };
  }

  onRemove(cb) {
    this._removeListeners.push(cb);
    return () => {
      this._removeListeners = this._removeListeners.filter((f) => f !== cb);
    };
  }

  _emitAdd(ent, id) {
    for (const cb of this._addListeners) cb(ent, id);
  }

  _emitRemove(ent, id) {
    for (const cb of this._removeListeners) cb(ent, id);
  }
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

export class Room {
  constructor(name, ws, wasmExports, targetWsUrl = "") {
    this.name = name;
    this.ws = ws;
    this.targetWsUrl = targetWsUrl;
    this.core = new WasmBridge(wasmExports || _wasmExports);
    this._schema = [];
    this.state = {
      entities: new EntityCollection(),
      getF32: (eid, field) => this.core.getF32(eid, field),
      getI32: (eid, field) => this.core.getI32(eid, field),
      getStr: (eid, field) => this.core.getStr(eid, field),
    };
    this._msgHandlers = new Map();
    this._stateListeners = [];
    this._timedListeners = [];
    this._leaveListeners = [];
    this._attachSocket(ws);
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
      for (const cb of this._leaveListeners) cb(ev.code || 1000);
    };
  }

  onMessage(type, cb) {
    this._msgHandlers.set(type, cb);
    return () => this._msgHandlers.delete(type);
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
  }

  send(type, data) {
    const body =
      typeof data === "string"
        ? textEncoder.encode(data)
        : data instanceof Uint8Array
        ? data
        : data !== undefined
        ? textEncoder.encode(JSON.stringify(data))
        : new Uint8Array(0);
    const frame = this.core.encodeMsg(type, body);
    this.ws.send(frame);
  }

  sendInput(bytes, reliable = false, tick = 0) {
    const body = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes || 0);
    const frame = this.core.encodeInput(body, reliable, tick);
    this.ws.send(frame);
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

  _syncEntities() {
    const ids = this.core.entityIds();
    for (const eid of ids) {
      let ent = this.state.entities.get(eid);
      const isNew = !ent;
      if (isNew) {
        ent = new EntityView(eid);
        this.state.entities.set(eid, ent);
      }
      for (const f of this._schema) {
        let val;
        if (f.kind === 1) val = this.core.getI32(eid, f.name);
        else if (f.kind === 2) val = this.core.getF32(eid, f.name);
        else if (f.kind === 3) val = this.core.getBool(eid, f.name);
        else if (f.kind === 4) val = this.core.getStr(eid, f.name);
        if (val !== undefined) ent[f.name] = val;
      }
      if (isNew) {
        this.state.entities._emitAdd(ent, eid);
      } else {
        ent._emitChange();
      }
    }
  }

  handlePacket(bytes) {
    if (!bytes || bytes.length === 0) return;
    this.core.feedPacket(bytes);
    let ev;
    while ((ev = this.core.popEvent()) !== null) {
      if (ev.kind === EVENT_SCHEMA_READY) {
        this._schema = this.core.schemaFields();
      } else if (ev.kind === EVENT_ENTITY_REMOVED) {
        const ent = this.state.entities.get(ev.a);
        if (ent) {
          this.state.entities.delete(ev.a);
          this.state.entities._emitRemove(ent, ev.a);
        }
      } else if (ev.kind === EVENT_STATE_UPDATED) {
        this._syncEntities();
        for (const cb of this._stateListeners) cb(this.state);
      } else if (ev.kind === EVENT_MESSAGE) {
        const cb = this._msgHandlers.get(ev.name);
        if (cb) cb(decodeMessageValue(ev.data), ev.data);
      } else if (ev.kind === EVENT_TIMED) {
        for (const cb of this._timedListeners) cb(ev.a, ev.b, ev.data);
      }
    }
  }

  async reconnect() {
    if (!this.targetWsUrl) {
      throw new Error("no WebSocket URL recorded for reconnect");
    }
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(this.targetWsUrl);
      ws.onopen = () => {
        this.ws = ws;
        this._attachSocket(ws);
        resolve(this);
      };
      ws.onerror = (err) => reject(err);
    });
  }

  leave() {
    if (this.ws) this.ws.close();
    this.core.destroy();
  }
}

/** WebSocket URL for a matchmaking seat reservation: its port, room path and token. */
export function seatWsUrl(baseWsUrl, seat) {
  if (!seat || !seat.wsPort) return baseWsUrl;
  const u = new URL(baseWsUrl);
  u.port = String(seat.wsPort);
  if (seat.wsPath) u.pathname = seat.wsPath;
  if (seat.seatToken) u.searchParams.set("seatToken", seat.seatToken);
  return u.toString();
}

export class Client {
  constructor(url, wasmUrlOrBytes) {
    this.httpUrl = url.replace(/\/$/, "");
    this.wsUrl = this.httpUrl.replace(/^http/, "ws");
    this.wasmUrlOrBytes = wasmUrlOrBytes;
  }

  async joinOrCreate(roomName) {
    const wasmExports = await loadCygWasm(this.wasmUrlOrBytes);
    let targetWs = this.wsUrl;
    if (this.httpUrl.startsWith("http")) {
      const res = await fetch(`${this.httpUrl}/matchmake/joinOrCreate/${encodeURIComponent(roomName)}`, {
        method: "POST",
      });
      if (!res.ok) {
        throw new Error(`matchmake failed (${res.status}): ${await res.text()}`);
      }
      const seat = await res.json();
      targetWs = seatWsUrl(this.wsUrl, seat);
    }
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(targetWs);
      ws.onopen = () => resolve(new Room(roomName, ws, wasmExports, targetWs));
      ws.onerror = (err) => reject(err);
    });
  }
}
