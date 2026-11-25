// CYG Browser / Web Client SDK backed by shared `cyg_client.wasm` core.
// Same protocol, schema, state, prediction, reconciliation, and interpolation as native `.so`.

const EVENT_NONE = 0;
const EVENT_SCHEMA_READY = 1;
const EVENT_STATE_UPDATED = 2;
const EVENT_ENTITY_REMOVED = 3;
const EVENT_MESSAGE = 4;
const EVENT_TIMED = 5;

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
    if (typeof process !== "undefined" && process.versions?.node && url instanceof URL && url.protocol === "file:") {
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
    this.scratchCap = 4096;
    this.inPtr = exports.cyg_client_alloc(this.scratchCap);
    this.outPtr = exports.cyg_client_alloc(this.scratchCap);
    this.namePtr = exports.cyg_client_alloc(256);
    this.metaPtr = exports.cyg_client_alloc(32); // u32 a, b, nameLen, dataLen, f32[3]
  }

  _memU8() {
    return new Uint8Array(this.w.memory.buffer);
  }

  _memDV() {
    return new DataView(this.w.memory.buffer);
  }

  _writeIn(bytes) {
    if (bytes.byteLength > this.scratchCap) {
      throw new Error("packet exceeds scratch capacity");
    }
    this._memU8().set(bytes, this.inPtr);
    return bytes.byteLength;
  }

  encodeInput(bytes, reliable, tick) {
    const len = this._writeIn(bytes);
    const n = this.w.cyg_client_encode_input(
      this.ptr,
      reliable ? 1 : 0,
      tick >>> 0,
      this.inPtr,
      len,
      this.outPtr,
      this.scratchCap
    );
    return this._memU8().slice(this.outPtr, this.outPtr + n);
  }

  encodeMsg(type, bytes) {
    const k = textEncoder.encode(type);
    this._memU8().set(k, this.namePtr);
    const len = this._writeIn(bytes);
    const n = this.w.cyg_client_encode_msg(
      this.ptr,
      this.namePtr,
      k.byteLength,
      this.inPtr,
      len,
      this.outPtr,
      this.scratchCap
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
    const kind = this.w.cyg_client_pop_event(
      this.ptr,
      aPtr,
      bPtr,
      this.namePtr,
      256,
      nLenPtr,
      this.outPtr,
      this.scratchCap,
      dLenPtr
    );
    if (kind === EVENT_NONE) return null;
    const dv = this._memDV();
    const u8 = this._memU8();
    const a = dv.getUint32(aPtr, true);
    const b = dv.getUint32(bPtr, true);
    const nLen = dv.getInt32(nLenPtr, true);
    const dLen = dv.getInt32(dLenPtr, true);
    return {
      kind,
      a,
      b,
      name: nLen > 0 ? textDecoder.decode(u8.subarray(this.namePtr, this.namePtr + nLen)) : "",
      data: dLen > 0 ? u8.slice(this.outPtr, this.outPtr + dLen) : new Uint8Array(0),
    };
  }

  getF32(entityId, name) {
    const k = textEncoder.encode(name);
    this._memU8().set(k, this.namePtr);
    if (this.w.cyg_client_get_f32(this.ptr, entityId, this.namePtr, k.byteLength, this.metaPtr)) {
      return this._memDV().getFloat32(this.metaPtr, true);
    }
    return undefined;
  }

  getI32(entityId, name) {
    const k = textEncoder.encode(name);
    this._memU8().set(k, this.namePtr);
    if (this.w.cyg_client_get_i32(this.ptr, entityId, this.namePtr, k.byteLength, this.metaPtr)) {
      return this._memDV().getInt32(this.metaPtr, true);
    }
    return undefined;
  }

  getStr(entityId, name) {
    const k = textEncoder.encode(name);
    this._memU8().set(k, this.namePtr);
    const n = this.w.cyg_client_get_str(
      this.ptr,
      entityId,
      this.namePtr,
      k.byteLength,
      this.outPtr,
      this.scratchCap
    );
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

export class Room {
  constructor(name, ws, wasmExports) {
    this.name = name;
    this.ws = ws;
    this.core = new WasmBridge(wasmExports || _wasmExports);
    this.state = {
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
        : data
        ? new Uint8Array(data)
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

  handlePacket(bytes) {
    if (!bytes || bytes.length === 0) return;
    this.core.feedPacket(bytes);
    let ev;
    while ((ev = this.core.popEvent()) !== null) {
      if (ev.kind === EVENT_STATE_UPDATED) {
        for (const cb of this._stateListeners) cb(this.state);
      } else if (ev.kind === EVENT_MESSAGE) {
        const cb = this._msgHandlers.get(ev.name);
        if (cb) cb(ev.data);
      } else if (ev.kind === EVENT_TIMED) {
        for (const cb of this._timedListeners) cb(ev.a, ev.b, ev.data);
      }
    }
  }

  leave() {
    if (this.ws) this.ws.close();
    this.core.destroy();
  }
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
      if (seat && seat.wsPort) {
        const u = new URL(this.wsUrl);
        u.port = String(seat.wsPort);
        targetWs = u.toString();
      }
    }
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(targetWs);
      ws.onopen = () => resolve(new Room(roomName, ws, wasmExports));
      ws.onerror = (err) => reject(err);
    });
  }
}
