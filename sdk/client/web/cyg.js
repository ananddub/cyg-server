// CYG Browser / JS Client SDK (Colyseus-style Room, State, Messages, Timed Sync)
// Connects over WebSocket to `engine-server` binary FrameHeader protocol.

const OPCODE_INPUT = 1;
const TAG_STATE = 0x01;
const TAG_MESSAGE = 0x02;
const TAG_STATE_TIMED = 0x03;
const TAG_SCHEMA = 0x04;

const OP_UPSERT = 1;
const OP_REMOVE = 2;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

export function encodeFrame(opcode, flags, seq, tick, payload) {
  const body = payload instanceof Uint8Array ? payload : new Uint8Array(payload || 0);
  const out = new Uint8Array(8 + body.byteLength);
  const view = new DataView(out.buffer);
  view.setUint8(0, opcode);
  view.setUint8(1, flags);
  view.setUint16(2, seq & 0xffff, true);
  view.setUint32(4, tick >>> 0, true);
  out.set(body, 8);
  return out;
}

export function encodeMessagePayload(type, data) {
  const k = textEncoder.encode(type);
  const body =
    typeof data === "string"
      ? textEncoder.encode(data)
      : data instanceof Uint8Array
      ? data
      : data
      ? new Uint8Array(data)
      : new Uint8Array(0);
  const out = new Uint8Array(3 + k.byteLength + body.byteLength);
  const view = new DataView(out.buffer);
  out[0] = TAG_MESSAGE;
  view.setUint16(1, k.byteLength, true);
  out.set(k, 3);
  out.set(body, 3 + k.byteLength);
  return out;
}

export class Room {
  constructor(name, ws) {
    this.name = name;
    this.ws = ws;
    this.seq = 1;
    this.state = { entities: new Map() };
    this._fields = new Map(); // fieldId -> { name, kind }
    this._msgHandlers = new Map();
    this._stateListeners = [];
    this._timedListeners = [];
    this._leaveListeners = [];
    this._attachSocket(ws);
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
    const payload = encodeMessagePayload(type, data);
    const frame = encodeFrame(OPCODE_INPUT, 1, this.seq++, 0, payload);
    this.ws.send(frame);
  }

  sendInput(bytes, reliable = false, tick = 0) {
    const frame = encodeFrame(OPCODE_INPUT, reliable ? 1 : 0, this.seq++, tick, bytes);
    this.ws.send(frame);
  }

  leave() {
    if (this.ws) this.ws.close();
  }

  handlePacket(bytes) {
    if (!bytes || bytes.length === 0) return;
    const tag = bytes[0];
    if (tag === TAG_SCHEMA) {
      const desc = textDecoder.decode(bytes.subarray(1));
      this._applySchemaDescriptor(desc);
      return;
    }
    if (tag === TAG_MESSAGE) {
      if (bytes.length < 3) return;
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const kLen = view.getUint16(1, true);
      if (bytes.length < 3 + kLen) return;
      const type = textDecoder.decode(bytes.subarray(3, 3 + kLen));
      const payload = bytes.subarray(3 + kLen);
      const cb = this._msgHandlers.get(type);
      if (cb) cb(payload);
      return;
    }
    if (tag === TAG_STATE_TIMED) {
      if (bytes.length < 9) return;
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const serverMs = view.getUint32(1, true);
      const inputSeq = view.getUint32(5, true);
      const payload = bytes.subarray(9);
      for (const cb of this._timedListeners) cb(serverMs, inputSeq, payload);
      return;
    }
    if (tag === TAG_STATE) {
      this._applyStateDelta(bytes.subarray(1));
    }
  }

  _applySchemaDescriptor(desc) {
    this._fields.clear();
    if (!desc) return;
    for (const part of desc.split(",")) {
      const [idStr, kindStr, name] = part.split(":");
      if (name) {
        this._fields.set(Number(idStr), { kind: Number(kindStr), name });
      }
    }
  }

  _applyStateDelta(buf) {
    const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    let pos = 0;
    while (pos < buf.length) {
      const op = buf[pos++];
      if (op === OP_REMOVE) {
        if (pos + 4 > buf.length) break;
        const eid = view.getInt32(pos, true);
        pos += 4;
        this.state.entities.delete(eid);
      } else if (op === OP_UPSERT) {
        if (pos + 6 > buf.length) break;
        const eid = view.getInt32(pos, true);
        pos += 4;
        const fid = buf[pos++];
        const tag = buf[pos++];
        let val;
        if (tag === 1) {
          if (pos + 4 > buf.length) break;
          val = view.getInt32(pos, true);
          pos += 4;
        } else if (tag === 2) {
          if (pos + 4 > buf.length) break;
          val = view.getFloat32(pos, true);
          pos += 4;
        } else if (tag === 3) {
          if (pos + 1 > buf.length) break;
          val = buf[pos++] !== 0;
        } else if (tag === 4) {
          if (pos + 2 > buf.length) break;
          const sLen = view.getUint16(pos, true);
          pos += 2;
          if (pos + sLen > buf.length) break;
          val = textDecoder.decode(buf.subarray(pos, pos + sLen));
          pos += sLen;
        } else {
          break;
        }
        let ent = this.state.entities.get(eid);
        if (!ent) {
          ent = { id: eid };
          this.state.entities.set(eid, ent);
        }
        const meta = this._fields.get(fid);
        ent[meta ? meta.name : `f${fid}`] = val;
      } else {
        break;
      }
    }
    for (const cb of this._stateListeners) cb(this.state);
  }
}

export class Client {
  constructor(url) {
    this.httpUrl = url.replace(/\/$/, "");
    this.wsUrl = this.httpUrl.replace(/^http/, "ws");
  }

  async joinOrCreate(roomName) {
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
      ws.onopen = () => resolve(new Room(roomName, ws));
      ws.onerror = (err) => reject(err);
    });
  }
}
