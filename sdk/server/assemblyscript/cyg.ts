// @ts-nocheck — AssemblyScript Room SDK (compile with: asc --runtime incremental --transform ./transform.mjs)
// Colyseus-style Schema, MapSchema, Room, Client, Reader, and `this.ctx`.

// --- Internal Host C-ABI Imports (hidden from room authors) ---

@external("env", "host_log")
declare function _log(level: i32, ptr: usize, len: i32): void;

@external("env", "host_send_to")
declare function _sendTo(playerId: i32, reliable: i32, ptr: usize, len: i32): void;

@external("env", "host_broadcast")
declare function _broadcast(reliable: i32, ptr: usize, len: i32): void;

@external("env", "host_send_msg")
declare function _sendMsg(playerId: i32, kindPtr: usize, kindLen: i32, ptr: usize, len: i32): void;

@external("env", "host_emit_msg")
declare function _emitMsg(kindPtr: usize, kindLen: i32, ptr: usize, len: i32): void;

@external("env", "host_sync_state")
declare function _syncState(reliable: i32, ptr: usize, len: i32): void;

@external("env", "host_sync_timed")
declare function _syncTimed(playerId: i32, sNowMs: u32, inputSeq: u32, reliable: i32, ptr: usize, len: i32): void;

@external("env", "host_entity_remove")
declare function _entityRemove(entityId: i32): void;

@external("env", "host_entity_set_i32")
declare function _entitySetI32(entityId: i32, fieldId: i32, reliable: i32, val: i32): void;

@external("env", "host_entity_set_f32")
declare function _entitySetF32(entityId: i32, fieldId: i32, reliable: i32, val: f32): void;

@external("env", "host_entity_set_bool")
declare function _entitySetBool(entityId: i32, fieldId: i32, reliable: i32, val: i32): void;

@external("env", "host_entity_set_str")
declare function _entitySetStr(entityId: i32, fieldId: i32, reliable: i32, ptr: usize, len: i32): void;

@external("env", "host_entity_flush")
declare function _entityFlush(): void;

@external("env", "host_random_u32")
declare function _randomU32(): u32;

@external("env", "host_room_id")
declare function _roomId(outPtr: usize, maxLen: i32): i32;

@external("env", "host_kick_player")
declare function _kickPlayer(playerId: i32): void;

@external("env", "host_finish_match")
declare function _finishMatch(winnerId: i32): void;

@external("env", "host_spatial_upsert")
declare function _spatialUpsert(entityId: i32, x: f32, y: f32): void;

@external("env", "host_spatial_remove")
declare function _spatialRemove(entityId: i32): void;

@external("env", "host_spatial_query")
declare function _spatialQuery(x: f32, y: f32, radius: f32, outPtr: usize, maxResults: i32): i32;

@external("env", "host_physics_spawn_body")
declare function _physicsSpawn(entityId: i32, kind: i32, x: f32, y: f32, radius: f32): i32;

@external("env", "host_physics_step")
declare function _physicsStep(dt: f32): void;

@external("env", "host_physics_position")
declare function _physicsPosition(entityId: i32, outPtr: usize): i32;

@external("env", "host_voice_set_position")
declare function _voiceSetPosition(playerId: i32, x: f32, y: f32, z: f32): void;

@external("env", "host_voice_set_mute")
declare function _voiceSetMute(playerId: i32, muted: i32): void;

@external("env", "host_voice_set_deafened")
declare function _voiceSetDeafened(playerId: i32, deafened: i32): void;

@external("env", "host_voice_set_peer_mute")
declare function _voiceSetPeerMute(listenerId: i32, speakerId: i32, muted: i32): void;

@external("env", "host_nav_init_grid")
declare function _navInitGrid(w: i32, h: i32): i32;

@external("env", "host_nav_set_blocked")
declare function _navSetBlocked(x: i32, y: i32, blocked: i32): void;

@external("env", "host_nav_find_path")
declare function _navFindPath(sx: i32, sy: i32, gx: i32, gy: i32, outPtr: usize, maxPoints: i32): i32;

@external("env", "host_clock_ticks")
declare function _clockTicks(): i32;

@external("env", "host_clock_ms")
declare function _clockMs(): f64;

@external("env", "host_client_rtt")
declare function _clientRtt(playerId: i32): f32;

@external("env", "host_client_jitter")
declare function _clientJitter(playerId: i32): f32;

@external("env", "host_rewind_record")
declare function _rewindRecord(entityId: i32, x: f32, y: f32, z: f32): void;

@external("env", "host_rewind_sample")
declare function _rewindSample(entityId: i32, targetTick: f32, outPtr: usize): i32;

@external("env", "host_rewind_at_rtt")
declare function _rewindAtRtt(entityId: i32, playerId: i32, tickRate: f32, outPtr: usize): i32;

@external("env", "host_rewind_remove")
declare function _rewindRemove(entityId: i32): void;

@external("env", "host_register_schema")
declare function _registerSchema(ptr: usize, len: i32): void;

@external("env", "host_allow_reconnection")
declare function _allowReconnection(playerId: i32, seconds: i32): void;

@external("env", "host_set_locked")
declare function _setLocked(locked: i32): void;

@external("env", "host_set_max_clients")
declare function _setMaxClients(maxClients: i32): void;

export function _registerSchemaDesc(desc: string): void {
  const buf = String.UTF8.encode(desc);
  _registerSchema(changetype<usize>(buf), buf.byteLength);
}

// --- Schema & MapSchema (Colyseus-style State) ---

let _nextEntityId: i32 = 1;

export class Schema {
  readonly _entityId: i32 = _nextEntityId++;

  protected _syncI32(fieldId: u8, val: i32, reliable: bool): void {
    _entitySetI32(this._entityId, <i32>fieldId, reliable ? 1 : 0, val);
  }

  protected _syncF32(fieldId: u8, val: f32, reliable: bool): void {
    _entitySetF32(this._entityId, <i32>fieldId, reliable ? 1 : 0, val);
  }

  protected _syncBool(fieldId: u8, val: bool, reliable: bool): void {
    _entitySetBool(this._entityId, <i32>fieldId, reliable ? 1 : 0, val ? 1 : 0);
  }

  protected _syncStr(fieldId: u8, val: string, reliable: bool): void {
    const buf = String.UTF8.encode(val);
    _entitySetStr(this._entityId, <i32>fieldId, reliable ? 1 : 0, changetype<usize>(buf), buf.byteLength);
  }

  _syncAll(): void {}

  _remove(): void {
    _entityRemove(this._entityId);
  }
}

export class MapSchema<V extends Schema> {
  private inner: Map<string, V> = new Map<string, V>();

  get size(): i32 {
    return this.inner.size;
  }

  has(key: string): bool {
    return this.inner.has(key);
  }

  get(key: string): V | null {
    return this.inner.has(key) ? this.inner.get(key) : null;
  }

  set(key: string, value: V): void {
    if (this.inner.has(key)) {
      const prev = this.inner.get(key);
      if (prev._entityId != value._entityId) {
        prev._remove();
      }
    }
    this.inner.set(key, value);
    value._syncAll();
  }

  delete(key: string): bool {
    if (!this.inner.has(key)) return false;
    const prev = this.inner.get(key);
    prev._remove();
    return this.inner.delete(key);
  }

  clear(): void {
    const vals = this.inner.values();
    for (let i = 0; i < vals.length; i++) {
      vals[i]._remove();
    }
    this.inner.clear();
  }

  keys(): string[] {
    return this.inner.keys();
  }

  values(): V[] {
    return this.inner.values();
  }
}

export class ArraySchema<T> {
  private inner: Array<T> = new Array<T>();

  get length(): i32 {
    return this.inner.length;
  }

  @operator("[]")
  get(index: i32): T {
    return this.inner[index];
  }

  @operator("[]=")
  set(index: i32, value: T): void {
    this.inner[index] = value;
  }

  push(value: T): i32 {
    return this.inner.push(value);
  }

  pop(): T {
    return this.inner.pop();
  }

  clear(): void {
    this.inner.length = 0;
  }

  toArray(): Array<T> {
    return this.inner;
  }
}

// --- Binary Payload Reader ---

export class Reader {
  private data: Uint8Array;
  private view: DataView;
  private pos: i32 = 0;

  constructor(data: Uint8Array) {
    this.data = data;
    this.view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  }

  get remaining(): i32 {
    return this.data.length - this.pos;
  }

  u8(): u8 {
    if (this.pos + 1 > this.data.length) return 0;
    const v = this.data[this.pos];
    this.pos += 1;
    return v;
  }

  bool(): bool {
    return this.u8() != 0;
  }

  i32(): i32 {
    if (this.pos + 4 > this.data.length) return 0;
    const v = this.view.getInt32(this.pos, true);
    this.pos += 4;
    return v;
  }

  u32(): u32 {
    if (this.pos + 4 > this.data.length) return 0;
    const v = this.view.getUint32(this.pos, true);
    this.pos += 4;
    return v;
  }

  f32(): f32 {
    if (this.pos + 4 > this.data.length) return 0.0;
    const v = this.view.getFloat32(this.pos, true);
    this.pos += 4;
    return v;
  }

  str(): string {
    const len = <i32>this.u32();
    if (len <= 0 || this.pos + len > this.data.length) return "";
    const s = String.UTF8.decodeUnsafe(this.data.dataStart + this.pos, len);
    this.pos += len;
    return s;
  }

  bytes(): Uint8Array {
    return this.data.subarray(this.pos);
  }
}

// --- Typed Message Base ---

export class Message {
  _decode(_r: Reader): void {}
}

// --- Client & Subsystems ---

export class Client {
  readonly id: i32;
  readonly sessionId: string;

  constructor(id: i32) {
    this.id = id;
    this.sessionId = id.toString();
  }

  send<T = Uint8Array>(type: string, data: T): void {
    const k = String.UTF8.encode(type);
    if (isString<T>()) {
      const buf = String.UTF8.encode(changetype<string>(data));
      _sendMsg(this.id, changetype<usize>(k), k.byteLength, changetype<usize>(buf), buf.byteLength);
    } else {
      const arr = changetype<Uint8Array>(data);
      _sendMsg(this.id, changetype<usize>(k), k.byteLength, arr.dataStart, arr.byteLength);
    }
  }

  sendRaw(data: Uint8Array, reliable: bool = true): void {
    _sendTo(this.id, reliable ? 1 : 0, data.dataStart, data.byteLength);
  }

  sendTimed(serverMs: u32, inputSeq: u32, data: Uint8Array, reliable: bool = false): void {
    _syncTimed(this.id, serverMs, inputSeq, reliable ? 1 : 0, data.dataStart, data.byteLength);
  }

  get rtt(): f32 {
    return _clientRtt(this.id);
  }

  get jitter(): f32 {
    return _clientJitter(this.id);
  }

  leave(): void {
    _kickPlayer(this.id);
  }
}

export class LogCtx {
  info(msg: string): void {
    const buf = String.UTF8.encode(msg);
    _log(2, changetype<usize>(buf), buf.byteLength);
  }
  warn(msg: string): void {
    const buf = String.UTF8.encode(msg);
    _log(3, changetype<usize>(buf), buf.byteLength);
  }
  error(msg: string): void {
    const buf = String.UTF8.encode(msg);
    _log(4, changetype<usize>(buf), buf.byteLength);
  }
}

export class RngCtx {
  nextU32(): u32 {
    return _randomU32();
  }
  nextF32(): f32 {
    return <f32>_randomU32() / <f32>4294967296.0;
  }
}

export class SpatialCtx {
  upsert(client: Client, x: f32, y: f32): void {
    _spatialUpsert(client.id, x, y);
  }
  upsertId(entityId: i32, x: f32, y: f32): void {
    _spatialUpsert(entityId, x, y);
  }
  remove(client: Client): void {
    _spatialRemove(client.id);
  }
  removeId(entityId: i32): void {
    _spatialRemove(entityId);
  }
  query(x: f32, y: f32, radius: f32, out: Int32Array): i32 {
    return _spatialQuery(x, y, radius, out.dataStart, out.length);
  }
}

export class PhysicsCtx {
  spawnBall(client: Client, kind: i32, x: f32, y: f32, radius: f32): bool {
    return _physicsSpawn(client.id, kind, x, y, radius) != 0;
  }
  spawnBallId(entityId: i32, kind: i32, x: f32, y: f32, radius: f32): bool {
    return _physicsSpawn(entityId, kind, x, y, radius) != 0;
  }
  step(dt: f32): void {
    _physicsStep(dt);
  }
  /** Authoritative position of a spawned body (`found` is false if unknown). */
  position(entityId: i32): BodyPos {
    const pos = new BodyPos();
    if (_physicsPosition(entityId, _bodyScratch.dataStart) != 0) {
      pos.x = _bodyScratch[0];
      pos.y = _bodyScratch[1];
      pos.found = true;
    }
    return pos;
  }
}

export class BodyPos {
  x: f32 = 0;
  y: f32 = 0;
  found: bool = false;
}

const _bodyScratch = new Float32Array(2);

export class RewindPos {
  x: f32 = 0;
  y: f32 = 0;
  z: f32 = 0;
  found: bool = false;
}

const _rewindScratch = new Float32Array(3);

export class RewindCtx {
  record(client: Client, x: f32, y: f32, z: f32 = 0.0): void {
    _rewindRecord(client.id, x, y, z);
  }

  recordId(entityId: i32, x: f32, y: f32, z: f32 = 0.0): void {
    _rewindRecord(entityId, x, y, z);
  }

  sample(client: Client, targetTick: f32): RewindPos {
    return this.sampleId(client.id, targetTick);
  }

  sampleId(entityId: i32, targetTick: f32): RewindPos {
    const pos = new RewindPos();
    if (_rewindSample(entityId, targetTick, _rewindScratch.dataStart) != 0) {
      pos.x = _rewindScratch[0];
      pos.y = _rewindScratch[1];
      pos.z = _rewindScratch[2];
      pos.found = true;
    }
    return pos;
  }

  sampleForClient(target: Client, shooter: Client, tickRate: f32 = 60.0): RewindPos {
    const pos = new RewindPos();
    if (_rewindAtRtt(target.id, shooter.id, tickRate, _rewindScratch.dataStart) != 0) {
      pos.x = _rewindScratch[0];
      pos.y = _rewindScratch[1];
      pos.z = _rewindScratch[2];
      pos.found = true;
    }
    return pos;
  }

  remove(client: Client): void {
    _rewindRemove(client.id);
  }

  removeId(entityId: i32): void {
    _rewindRemove(entityId);
  }
}

export class NavCtx {
  initGrid(w: i32, h: i32): bool {
    return _navInitGrid(w, h) != 0;
  }

  setBlocked(x: i32, y: i32, blocked: bool): void {
    _navSetBlocked(x, y, blocked ? 1 : 0);
  }

  findPath(sx: i32, sy: i32, gx: i32, gy: i32, maxPoints: i32 = 128): Int32Array {
    if (maxPoints <= 0) return new Int32Array(0);
    const buf = new Int32Array(maxPoints * 2);
    const pts = _navFindPath(sx, sy, gx, gy, buf.dataStart, maxPoints);
    if (pts <= 0) return new Int32Array(0);
    return buf.slice(0, pts * 2);
  }
}

export class VoiceCtx {
  setPosition(playerId: i32, x: f32, y: f32, z: f32): void {
    _voiceSetPosition(playerId, x, y, z);
  }

  setMute(playerId: i32, muted: bool): void {
    _voiceSetMute(playerId, muted ? 1 : 0);
  }

  setDeafened(playerId: i32, deafened: bool): void {
    _voiceSetDeafened(playerId, deafened ? 1 : 0);
  }

  setPeerMute(listenerId: i32, speakerId: i32, muted: bool): void {
    _voiceSetPeerMute(listenerId, speakerId, muted ? 1 : 0);
  }
}

export class RoomCtx {
  readonly log: LogCtx = new LogCtx();
  readonly rng: RngCtx = new RngCtx();
  readonly spatial: SpatialCtx = new SpatialCtx();
  readonly physics: PhysicsCtx = new PhysicsCtx();
  readonly rewind: RewindCtx = new RewindCtx();
  readonly nav: NavCtx = new NavCtx();
  readonly voice: VoiceCtx = new VoiceCtx();

  clockTicks(): i32 {
    return _clockTicks();
  }

  clockMs(): f64 {
    return _clockMs();
  }
}

export type Messages = i32;
export type MessageHandler = (client: Client, msg: Reader, room: Room) => void;

export type TimerCallback = (room: Room) => void;

class RoomTimer {
  id: i32;
  nextMs: f64;
  intervalMs: f64;
  repeat: bool;
  cb: TimerCallback;

  constructor(id: i32, nextMs: f64, intervalMs: f64, repeat: bool, cb: TimerCallback) {
    this.id = id;
    this.nextMs = nextMs;
    this.intervalMs = intervalMs;
    this.repeat = repeat;
    this.cb = cb;
  }
}

export class RoomClock {
  private timers: Array<RoomTimer> = new Array<RoomTimer>();
  private nextId: i32 = 1;

  setTimeout(cb: TimerCallback, delayMs: f64): i32 {
    const id = this.nextId++;
    this.timers.push(new RoomTimer(id, _clockMs() + delayMs, 0.0, false, cb));
    return id;
  }

  setInterval(cb: TimerCallback, intervalMs: f64): i32 {
    const id = this.nextId++;
    const step = intervalMs > 1.0 ? intervalMs : 1.0;
    this.timers.push(new RoomTimer(id, _clockMs() + step, step, true, cb));
    return id;
  }

  clear(timerId: i32): void {
    for (let i = 0; i < this.timers.length; i++) {
      if (this.timers[i].id == timerId) {
        this.timers.splice(i, 1);
        return;
      }
    }
  }

  clearAll(): void {
    this.timers.length = 0;
  }

  /** @internal */
  _step(room: Room, nowMs: f64): void {
    for (let i = 0; i < this.timers.length; ) {
      const t = this.timers[i];
      if (nowMs >= t.nextMs) {
        t.cb(room);
        if (t.repeat) {
          t.nextMs = nowMs + t.intervalMs;
          i++;
        } else {
          this.timers.splice(i, 1);
        }
      } else {
        i++;
      }
    }
  }
}

export class RoomPlugin {
  onCreate(_room: Room): void {}
  onJoin(_room: Room, _client: Client): void {}
  onTick(_room: Room, _tick: i32, _dt: f32): void {}
  onMessage(_room: Room, _client: Client, _type: string, _msg: Reader): bool {
    return false;
  }
  onLeave(_room: Room, _client: Client): void {}
  onDispose(_room: Room): void {}
}

export class Room {
  readonly ctx: RoomCtx = new RoomCtx();
  readonly clock: RoomClock = new RoomClock();
  maxClients: i32 = 16;
  protected clients: Map<i32, Client> = new Map<i32, Client>();
  private msgHandlers: Map<string, MessageHandler> = new Map<string, MessageHandler>();
  private plugins: Array<RoomPlugin> = new Array<RoomPlugin>();

  get roomId(): string {
    return _readHostRoomId();
  }

  use(plugin: RoomPlugin): Room {
    this.plugins.push(plugin);
    return this;
  }

  onCreate(): void {}
  onJoin(_client: Client): void {}
  onDrop(_client: Client): void {}
  onReconnect(_client: Client): void {}
  onTick(_tick: i32, _dt: f32): void {}
  onInput(_client: Client, _msg: Reader): void {}
  onLeave(_client: Client): void {}
  onDispose(): void {}

  allowReconnection(client: Client, seconds: i32 = 15): void {
    _allowReconnection(client.id, seconds);
  }

  lock(): void {
    _setLocked(1);
  }

  unlock(): void {
    _setLocked(0);
  }

  setMaxClients(n: i32): void {
    this.maxClients = n;
    _setMaxClients(n);
  }

  onMessage(type: string, handler: MessageHandler): void {
    this.msgHandlers.set(type, handler);
  }

  broadcast<T = Uint8Array>(type: string, data: T): void {
    const k = String.UTF8.encode(type);
    if (isString<T>()) {
      const buf = String.UTF8.encode(changetype<string>(data));
      _emitMsg(changetype<usize>(k), k.byteLength, changetype<usize>(buf), buf.byteLength);
    } else {
      const arr = changetype<Uint8Array>(data);
      _emitMsg(changetype<usize>(k), k.byteLength, arr.dataStart, arr.byteLength);
    }
  }

  broadcastRaw(data: Uint8Array, reliable: bool = false): void {
    _broadcast(reliable ? 1 : 0, data.dataStart, data.byteLength);
  }

  syncState(data: Uint8Array, reliable: bool = false): void {
    _syncState(reliable ? 1 : 0, data.dataStart, data.byteLength);
  }

  finishMatch(winner: Client): void {
    _finishMatch(winner.id);
  }

  /** @internal */
  _handleCreate(): void {
    this.onCreate();
    for (let i = 0; i < this.plugins.length; i++) {
      this.plugins[i].onCreate(this);
    }
  }

  /** @internal */
  _handleJoin(id: i32): void {
    const client = new Client(id);
    this.clients.set(id, client);
    for (let i = 0; i < this.plugins.length; i++) {
      this.plugins[i].onJoin(this, client);
    }
    this.onJoin(client);
  }

  /** @internal */
  _handleDrop(id: i32): void {
    if (this.clients.has(id)) {
      this.onDrop(this.clients.get(id));
    }
  }

  /** @internal */
  _handleReconnect(id: i32): void {
    const client = this.clients.has(id) ? this.clients.get(id) : new Client(id);
    this.clients.set(id, client);
    this.onReconnect(client);
  }

  /** @internal */
  _handleLeave(id: i32): void {
    if (this.clients.has(id)) {
      const client = this.clients.get(id);
      for (let i = 0; i < this.plugins.length; i++) {
        this.plugins[i].onLeave(this, client);
      }
      this.onLeave(client);
      this.clients.delete(id);
    }
  }

  /** @internal */
  _handleTick(tick: i32, dt: f32): void {
    this.clock._step(this, _clockMs());
    for (let i = 0; i < this.plugins.length; i++) {
      this.plugins[i].onTick(this, tick, dt);
    }
    this.onTick(tick, dt);
    _entityFlush();
  }

  /** @internal */
  _handleDispose(): void {
    this.clock.clearAll();
    for (let i = 0; i < this.plugins.length; i++) {
      this.plugins[i].onDispose(this);
    }
    this.onDispose();
  }

  /** @internal */
  _dispatchInput(id: i32, ptr: usize, len: i32): void {
    const client = this.clients.has(id) ? this.clients.get(id) : new Client(id);
    const bytes = new Uint8Array(len);
    memory.copy(bytes.dataStart, ptr, len);
    if (len >= 3 && bytes[0] == 0x02) {
      const kLen = (<i32>bytes[1]) | ((<i32>bytes[2]) << 8);
      if (len >= 3 + kLen) {
        const type = String.UTF8.decodeUnsafe(bytes.dataStart + 3, kLen);
        const payload = bytes.subarray(3 + kLen);
        for (let i = 0; i < this.plugins.length; i++) {
          if (this.plugins[i].onMessage(this, client, type, new Reader(payload))) {
            return;
          }
        }
        if (this.msgHandlers.has(type)) {
          const handler = this.msgHandlers.get(type);
          handler(client, new Reader(payload), this);
          return;
        }
      }
    }
    this.onInput(client, new Reader(bytes));
  }
}

// --- Guest Entrypoint Wiring ---

let _activeRoom: Room | null = null;
const _roomDefs: Map<string, () => Room> = new Map<string, () => Room>();

function _readHostRoomId(): string {
  const buf = new Uint8Array(128);
  const n = _roomId(buf.dataStart, 128);
  if (n <= 0) return "";
  return String.UTF8.decodeUnsafe(buf.dataStart, n);
}

export function defineRoom(name: string, factory: () => Room): void {
  _roomDefs.set(name, factory);
}

export class RelayRoom extends Room {
  onJoin(client: Client): void {
    this.broadcast("player_joined", client.id.toString());
  }

  onInput(client: Client, msg: Reader): void {
    const raw = msg.bytes();
    const keys = this.clients.keys();
    for (let i = 0; i < keys.length; i++) {
      const id = keys[i];
      if (id != client.id) {
        this.clients.get(id).sendRaw(raw, false);
      }
    }
  }

  onLeave(client: Client): void {
    this.broadcast("player_left", client.id.toString());
  }
}

export class QueueRoom extends Room {
  protected waiting: Array<Client> = new Array<Client>();
  targetSize: i32 = 2;

  onJoin(client: Client): void {
    this.waiting.push(client);
    if (this.waiting.length >= this.targetSize) {
      for (let i = 0; i < this.targetSize; i++) {
        const c = this.waiting.shift();
        c.send("match_ready", "ready");
      }
    }
  }

  onLeave(client: Client): void {
    const idx = this.waiting.indexOf(client);
    if (idx >= 0) this.waiting.splice(idx, 1);
  }
}

export class LobbyRoom extends Room {
  protected listings: Map<string, string> = new Map<string, string>();

  upsertRoom(roomId: string, meta: string): void {
    this.listings.set(roomId, meta);
    this.broadcast("room_update", roomId + ":" + meta);
  }

  removeRoom(roomId: string): void {
    if (this.listings.has(roomId)) {
      this.listings.delete(roomId);
      this.broadcast("room_remove", roomId);
    }
  }
}

export function mountRoom(room: Room): void {
  _activeRoom = room;
}

// The host asks for an input buffer before every `on_input`. One buffer is reused
// (grown geometrically) so input traffic never accumulates allocations.
let _inputBuf: usize = 0;
let _inputCap: i32 = 0;

export function alloc(len: i32): usize {
  if (len > _inputCap) {
    let cap: i32 = _inputCap > 0 ? _inputCap : 256;
    while (cap < len) cap <<= 1;
    if (_inputBuf != 0) heap.free(_inputBuf);
    _inputBuf = heap.alloc(<usize>cap);
    _inputCap = cap;
  }
  return _inputBuf;
}

export function on_create(): void {
  if (_activeRoom === null && _roomDefs.size > 0) {
    const id = _readHostRoomId();
    if (_roomDefs.has(id)) {
      _activeRoom = _roomDefs.get(id)();
    } else {
      const sep = id.indexOf("_") >= 0 ? id.indexOf("_") : id.indexOf(":");
      const prefix = sep > 0 ? id.slice(0, sep) : id;
      if (_roomDefs.has(prefix)) {
        _activeRoom = _roomDefs.get(prefix)();
      } else {
        const keys = _roomDefs.keys();
        _activeRoom = _roomDefs.get(keys[0])();
      }
    }
  }
  if (_activeRoom !== null) (_activeRoom as Room)._handleCreate();
}

export function on_join(id: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleJoin(id);
}

export function on_tick(tick: i32, dt: f32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleTick(tick, dt);
}

export function on_input(id: i32, ptr: usize, len: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._dispatchInput(id, ptr, len);
}

export function on_drop(id: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleDrop(id);
}

export function on_reconnect(id: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleReconnect(id);
}

export function on_leave(id: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleLeave(id);
}

export function on_dispose(): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleDispose();
}
