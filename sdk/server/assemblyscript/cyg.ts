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

@external("env", "host_entity_set_ref")
declare function _entitySetRef(entityId: i32, fieldId: i32, flags: i32, refId: i32): void;

@external("env", "host_map_declare")
declare function _mapDeclare(id: i32): void;

@external("env", "host_map_set")
declare function _mapSet(id: i32, keyPtr: usize, keyLen: i32, kind: i32, ptr: usize, len: i32): void;

@external("env", "host_map_remove")
declare function _mapRemove(id: i32, keyPtr: usize, keyLen: i32): void;

@external("env", "host_array_set")
declare function _arraySet(id: i32, index: i32, kind: i32, ptr: usize, len: i32): void;

@external("env", "host_array_truncate")
declare function _arrayTruncate(id: i32, length: i32): void;

@external("env", "host_set_root")
declare function _setRoot(id: i32): void;

@external("env", "host_interest_set")
declare function _interestSet(id: i32, x: f32, y: f32): void;

@external("env", "host_interest_observe")
declare function _interestObserve(playerId: i32, x: f32, y: f32, radius: f32): void;

@external("env", "host_interest_budget")
declare function _interestBudget(bytes: i32): void;

@external("env", "host_view_add")
declare function _viewAdd(playerId: i32, id: i32): void;

@external("env", "host_view_remove")
declare function _viewRemove(playerId: i32, id: i32): void;

@external("env", "host_view_has")
declare function _viewHas(playerId: i32, id: i32): i32;

@external("env", "host_room_type")
declare function _roomType(outPtr: usize, maxLen: i32): i32;

@external("env", "host_option")
declare function _option(scope: i32, playerId: i32, keyPtr: usize, keyLen: i32, outPtr: usize, maxLen: i32): i32;

@external("env", "host_set_metadata")
declare function _setMetadata(ptr: usize, len: i32): void;

@external("env", "host_set_private")
declare function _setPrivate(value: i32): void;

@external("env", "host_webhook")
declare function _webhook(requestId: i32, eventPtr: usize, eventLen: i32, ptr: usize, len: i32): i32;

@external("env", "host_set_unlisted")
declare function _setUnlisted(value: i32): void;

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

@external("env", "host_set_view_delay")
declare function _setViewDelay(playerId: i32, delayMs: f32): void;

@external("env", "host_rewind_record")
declare function _rewindRecord(entityId: i32, x: f32, y: f32, z: f32): void;

@external("env", "host_rewind_sample")
declare function _rewindSample(entityId: i32, targetTick: f32, outPtr: usize): i32;

@external("env", "host_rewind_at_rtt")
declare function _rewindAtRtt(entityId: i32, playerId: i32, tickRate: f32, outPtr: usize): i32;

@external("env", "host_rewind_remove")
declare function _rewindRemove(entityId: i32): void;

@external("env", "host_rewind_record_pose")
declare function _rewindRecordPose(
  entityId: i32, x: f32, y: f32, z: f32, qx: f32, qy: f32, qz: f32, qw: f32,
): void;

@external("env", "host_hitbox_sphere")
declare function _hitboxSphere(entityId: i32, part: i32, x: f32, y: f32, z: f32, radius: f32): void;

@external("env", "host_hitbox_box")
declare function _hitboxBox(
  entityId: i32, part: i32, x: f32, y: f32, z: f32, hx: f32, hy: f32, hz: f32,
): void;

@external("env", "host_hitbox_capsule")
declare function _hitboxCapsule(
  entityId: i32, part: i32, ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, radius: f32,
): void;

@external("env", "host_hitbox_clear")
declare function _hitboxClear(entityId: i32): void;

@external("env", "host_rewind_sweep")
declare function _rewindSweep(
  shooter: i32, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32,
  maxDistance: f32, radius: f32, ignore: i32, outPtr: usize,
): i32;

@external("env", "host_rewind_blast")
declare function _rewindBlast(
  shooter: i32, x: f32, y: f32, z: f32, radius: f32, ignore: i32, wallsShield: i32,
  outPtr: usize, maxHits: i32,
): i32;

@external("env", "host_wall_box")
declare function _wallBox(
  x: f32, y: f32, z: f32, halfX: f32, halfY: f32, halfZ: f32,
  qx: f32, qy: f32, qz: f32, qw: f32,
): void;

@external("env", "host_wall_sphere")
declare function _wallSphere(x: f32, y: f32, z: f32, radius: f32): void;

@external("env", "host_wall_capsule")
declare function _wallCapsule(
  ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, radius: f32,
): void;

@external("env", "host_wall_clear")
declare function _wallClear(): void;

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

// --- Schema, MapSchema, ArraySchema (Colyseus-style State) ---

let _nextEntityId: i32 = 1;

/** Anything replicated under its own id: a Schema object or a collection. */
export class SyncNode {
  readonly _entityId: i32 = _nextEntityId++;

  /** Send the complete content again (after being attached to the state). */
  _syncAll(): void {}

  /** Remove this node and everything it owns from the clients. */
  _remove(): void {
    _entityRemove(this._entityId);
  }
}

export class Schema extends SyncNode {
  // `flags`: bit 0 = reliable, bit 1 = visible only through a client view.
  protected _syncI32(fieldId: u8, val: i32, flags: i32): void {
    _entitySetI32(this._entityId, <i32>fieldId, flags, val);
  }

  protected _syncF32(fieldId: u8, val: f32, flags: i32): void {
    _entitySetF32(this._entityId, <i32>fieldId, flags, val);
  }

  protected _syncBool(fieldId: u8, val: bool, flags: i32): void {
    _entitySetBool(this._entityId, <i32>fieldId, flags, val ? 1 : 0);
  }

  protected _syncStr(fieldId: u8, val: string, flags: i32): void {
    const buf = String.UTF8.encode(val);
    _entitySetStr(this._entityId, <i32>fieldId, flags, changetype<usize>(buf), buf.byteLength);
  }

  protected _syncRef(fieldId: u8, child: SyncNode, flags: i32): void {
    _entitySetRef(this._entityId, <i32>fieldId, flags, child._entityId);
  }
}

const _valueScratch = new ArrayBuffer(4);

/** Send one collection element to the host as a map entry (`key`) or array slot. */
function _putElement<T>(id: i32, key: string | null, index: i32, value: T): void {
  let kind: i32 = 0;
  let buf: ArrayBuffer = _valueScratch;
  let len: i32 = 4;
  const out = changetype<usize>(_valueScratch);
  if (isString<T>()) {
    kind = 4;
    buf = String.UTF8.encode(changetype<string>(value));
    len = buf.byteLength;
  } else if (isReference<T>()) {
    kind = 5;
    store<i32>(out, changetype<SyncNode>(value)._entityId);
  } else if (isBoolean<T>()) {
    kind = 3;
    store<u8>(out, <u8>(value ? 1 : 0));
    len = 1;
  } else if (isFloat<T>()) {
    kind = 2;
    store<f32>(out, <f32>value);
  } else {
    kind = 1;
    store<i32>(out, <i32>value);
  }
  if (key !== null) {
    const k = String.UTF8.encode(key);
    _mapSet(id, changetype<usize>(k), k.byteLength, kind, changetype<usize>(buf), len);
  } else {
    _arraySet(id, index, kind, changetype<usize>(buf), len);
  }
  if (isReference<T>()) {
    if (!isString<T>()) changetype<SyncNode>(value)._syncAll();
  }
}

/** Remove the node behind a collection element, if it is one. */
function _dropElement<T>(value: T): void {
  if (isReference<T>()) {
    if (!isString<T>()) changetype<SyncNode>(value)._remove();
  }
}

/** String-keyed map of Schema objects, nested collections or primitive values. */
export class MapSchema<V> extends SyncNode {
  private inner: Map<string, V> = new Map<string, V>();

  get size(): i32 {
    return this.inner.size;
  }

  has(key: string): bool {
    return this.inner.has(key);
  }

  /** The value for `key`; `null` / zero when absent. */
  get(key: string): V {
    if (this.inner.has(key)) return this.inner.get(key);
    if (isReference<V>()) {
      return changetype<V>(0);
    } else {
      return <V>0;
    }
  }

  set(key: string, value: V): void {
    if (this.inner.has(key)) {
      const prev = this.inner.get(key);
      if (prev != value) _dropElement<V>(prev);
    }
    this.inner.set(key, value);
    _putElement<V>(this._entityId, key, 0, value);
  }

  delete(key: string): bool {
    if (!this.inner.has(key)) return false;
    _dropElement<V>(this.inner.get(key));
    const k = String.UTF8.encode(key);
    _mapRemove(this._entityId, changetype<usize>(k), k.byteLength);
    return this.inner.delete(key);
  }

  clear(): void {
    const keys = this.inner.keys();
    for (let i = 0; i < keys.length; i++) this.delete(keys[i]);
  }

  keys(): string[] {
    return this.inner.keys();
  }

  values(): V[] {
    return this.inner.values();
  }

  _syncAll(): void {
    _mapDeclare(this._entityId);
    const keys = this.inner.keys();
    for (let i = 0; i < keys.length; i++) {
      _putElement<V>(this._entityId, keys[i], 0, this.inner.get(keys[i]));
    }
  }

  _remove(): void {
    const values = this.inner.values();
    for (let i = 0; i < values.length; i++) _dropElement<V>(values[i]);
    _entityRemove(this._entityId);
  }
}

/** Ordered list of Schema objects, nested collections or primitive values. */
export class ArraySchema<T> extends SyncNode {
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
    if (index < this.inner.length) {
      const prev = this.inner[index];
      if (prev != value) _dropElement<T>(prev);
    }
    this.inner[index] = value;
    _putElement<T>(this._entityId, null, index, value);
  }

  push(value: T): i32 {
    const length = this.inner.push(value);
    _putElement<T>(this._entityId, null, length - 1, value);
    return length;
  }

  /** Remove and return the last element. A removed object can be added elsewhere. */
  pop(): T {
    const value = this.inner.pop();
    _arrayTruncate(this._entityId, this.inner.length);
    _dropElement<T>(value);
    return value;
  }

  removeAt(index: i32): T {
    const value = this.inner[index];
    this.inner.splice(index, 1);
    for (let i = index; i < this.inner.length; i++) {
      _putElement<T>(this._entityId, null, i, this.inner[i]);
    }
    _arrayTruncate(this._entityId, this.inner.length);
    _dropElement<T>(value);
    return value;
  }

  clear(): void {
    for (let i = 0; i < this.inner.length; i++) _dropElement<T>(this.inner[i]);
    this.inner.length = 0;
    _arrayTruncate(this._entityId, 0);
  }

  /** A copy of the elements; changing it does not change the synced array. */
  toArray(): Array<T> {
    return this.inner.slice(0);
  }

  _syncAll(): void {
    _arrayTruncate(this._entityId, this.inner.length);
    for (let i = 0; i < this.inner.length; i++) {
      _putElement<T>(this._entityId, null, i, this.inner[i]);
    }
  }

  _remove(): void {
    for (let i = 0; i < this.inner.length; i++) _dropElement<T>(this.inner[i]);
    _entityRemove(this._entityId);
  }
}

/** Read a host option value; `fallback` when it does not exist. */
function _readOption(scope: i32, playerId: i32, key: string, fallback: string): string {
  const k = String.UTF8.encode(key);
  let buf = new Uint8Array(256);
  let n = _option(scope, playerId, changetype<usize>(k), k.byteLength, buf.dataStart, buf.length);
  if (n > buf.length) {
    buf = new Uint8Array(n);
    n = _option(scope, playerId, changetype<usize>(k), k.byteLength, buf.dataStart, buf.length);
  }
  if (n < 0) return fallback;
  return String.UTF8.decodeUnsafe(buf.dataStart, n);
}

/** What a client may see of `.view()` fields. */
export class ClientView {
  constructor(private playerId: i32) {}

  add(node: SyncNode): void {
    _viewAdd(this.playerId, node._entityId);
  }

  remove(node: SyncNode): void {
    _viewRemove(this.playerId, node._entityId);
  }

  has(node: SyncNode): bool {
    return _viewHas(this.playerId, node._entityId) != 0;
  }
}

/**
 * Area of interest: players receive only the positioned objects near them. Place
 * an object with `add` (again whenever it moves) and say where each player looks
 * from with `observe`. A player with no `observe` sees no placed object.
 */
export class InterestCtx {
  /** Place a synced object, normally a `Schema` held in a map. */
  add(node: SyncNode, x: f32, y: f32): void {
    _interestSet(node._entityId, x, y);
  }

  /** Where a client looks from; radius `0` uses `netcode.aoi.view_radius`. */
  observe(client: Client, x: f32, y: f32, radius: f32 = 0.0): void {
    _interestObserve(client.id, x, y, radius);
  }

  /**
   * Bytes of `.unreliable()` fields of placed objects sent to each player per
   * tick, nearest first; `0` sends every change. Reliable fields are always sent.
   */
  set budget(bytes: i32) {
    _interestBudget(bytes);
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

  get view(): ClientView {
    return new ClientView(this.id);
  }

  /** A join option the client sent to matchmaking, as text. */
  option(key: string, fallback: string = ""): string {
    return _readOption(1, this.id, key, fallback);
  }

  /** A claim of the verified identity token (for example `"sub"`). */
  auth(key: string, fallback: string = ""): string {
    return _readOption(2, this.id, key, fallback);
  }

  /** All join options as JSON, or `""`. */
  get optionsJson(): string {
    return _readOption(1, this.id, "", "");
  }

  /** All identity claims as JSON, or `""` for an anonymous client. */
  get authJson(): string {
    return _readOption(2, this.id, "", "");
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

  /**
   * How far behind the server this player draws others, in milliseconds (their
   * interpolation delay). Lag compensation adds it to the round trip.
   */
  set viewDelay(ms: f32) {
    _setViewDelay(this.id, ms);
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
/** A sweep's result: `[kind]` and a hit record. */
const _hitScratch = new ArrayBuffer(28);
/** Most entities one blast reports. */
const MAX_BLAST_HITS: i32 = 128;
const _blastScratch = new ArrayBuffer(24 * MAX_BLAST_HITS);

/** What a ray struck. */
export class RayHit {
  /** An entity was hit. */
  found: bool = false;
  /** A wall was met first; only `distance` and the point are set. */
  blocked: bool = false;
  entityId: i32 = 0;
  /** The number the hitbox was given, for instance the head's. */
  part: i32 = 0;
  distance: f32 = 0;
  x: f32 = 0;
  y: f32 = 0;
  z: f32 = 0;
}

/** The hit record at `at`. */
function readHit(hit: RayHit, at: usize): void {
  hit.entityId = load<i32>(at);
  hit.part = load<i32>(at, 4);
  hit.distance = load<f32>(at, 8);
  hit.x = load<f32>(at, 12);
  hit.y = load<f32>(at, 16);
  hit.z = load<f32>(at, 20);
}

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

  /** Record a position and orientation (a quaternion) for this tick. */
  recordPose(entityId: i32, x: f32, y: f32, z: f32, qx: f32, qy: f32, qz: f32, qw: f32): void {
    _rewindRecordPose(entityId, x, y, z, qx, qy, qz, qw);
  }

  /** `recordPose` for a 3D entity turned `yaw` radians about +Y. */
  recordYaw(entityId: i32, x: f32, y: f32, z: f32, yaw: f32): void {
    _rewindRecordPose(entityId, x, y, z, 0.0, Mathf.sin(yaw / 2.0), 0.0, Mathf.cos(yaw / 2.0));
  }

  /** `recordPose` for a 2D entity in the x-y plane, turned `angle` radians. */
  recordAngle(entityId: i32, x: f32, y: f32, angle: f32): void {
    _rewindRecordPose(entityId, x, y, 0.0, 0.0, 0.0, Mathf.sin(angle / 2.0), Mathf.cos(angle / 2.0));
  }

  /**
   * Give an entity a ball that `raycast` can hit, centred at `(x, y, z)` from the
   * entity's position, turning with it. Add shapes once, at most 16 an entity.
   */
  hitSphere(entityId: i32, part: i32, radius: f32, x: f32 = 0.0, y: f32 = 0.0, z: f32 = 0.0): void {
    _hitboxSphere(entityId, part, x, y, z, radius);
  }

  /** A box with these half sizes, aligned with the entity's own axes. */
  hitBox(
    entityId: i32, part: i32, halfX: f32, halfY: f32, halfZ: f32,
    x: f32 = 0.0, y: f32 = 0.0, z: f32 = 0.0,
  ): void {
    _hitboxBox(entityId, part, x, y, z, halfX, halfY, halfZ);
  }

  /** Everything within `radius` of the segment from `a` to `b`. */
  hitCapsule(
    entityId: i32, part: i32, ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, radius: f32,
  ): void {
    _hitboxCapsule(entityId, part, ax, ay, az, bx, by, bz, radius);
  }

  clearHitboxes(entityId: i32): void {
    _hitboxClear(entityId);
  }

  /**
   * The nearest hit of a ray, with every entity where `shooter` saw it when they
   * acted (their round trip, view delay and time in the command queue). The
   * shooter's own entity (`shooter.id`) is passed through unless `ignore` names
   * another. A wall in the way stops the ray (`blocked`).
   */
  raycast(
    shooter: Client, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32,
    maxDistance: f32 = 10000.0, ignore: i32 = i32.MIN_VALUE,
  ): RayHit {
    const skip = ignore == i32.MIN_VALUE ? shooter.id : ignore;
    return this.cast(shooter.id, ox, oy, oz, dx, dy, dz, maxDistance, 0.0, skip);
  }

  /**
   * A ball of `radius` moved from one point to another against everything as it
   * is now, for a projectile's path over one tick: call it each tick and move the
   * projectile on if nothing is met. `ignore` is usually its owner. The hit's
   * point is where the ball's centre is on contact.
   */
  sweep(
    fromX: f32, fromY: f32, fromZ: f32, toX: f32, toY: f32, toZ: f32,
    radius: f32, ignore: i32,
  ): RayHit {
    const dx = toX - fromX;
    const dy = toY - fromY;
    const dz = toZ - fromZ;
    const length = Mathf.sqrt(dx * dx + dy * dy + dz * dz);
    if (!(length > 0.0)) return new RayHit();
    return this.cast(0, fromX, fromY, fromZ, dx, dy, dz, length, radius, ignore);
  }

  /**
   * Everything with a hitbox within `radius` of a point, nearest first (at most
   * 128), each with its nearest part, that part's nearest point and the distance
   * to it. Entities are where `shooter` saw them; `null` takes them as they are,
   * which suits an explosion the server decides. A part behind a wall is spared
   * unless `wallsShield` is `false`.
   */
  blast(
    x: f32, y: f32, z: f32, radius: f32, shooter: Client | null = null,
    ignore: i32 = i32.MIN_VALUE, wallsShield: bool = true,
  ): Array<RayHit> {
    const out = changetype<usize>(_blastScratch);
    const who = shooter === null ? 0 : shooter.id;
    const count = _rewindBlast(
      who, x, y, z, radius, ignore, wallsShield ? 1 : 0, out, MAX_BLAST_HITS,
    );
    const hits = new Array<RayHit>(count);
    for (let i = 0; i < count; i++) {
      const hit = new RayHit();
      hit.found = true;
      readHit(hit, out + i * 24);
      hits[i] = hit;
    }
    return hits;
  }

  /**
   * A wall that stops rays, projectiles and blasts: a box with these half sizes,
   * turned `yaw` radians about +Y. Walls stay until `clearWalls`; at most 4096.
   */
  wallBox(
    x: f32, y: f32, z: f32, halfX: f32, halfY: f32, halfZ: f32, yaw: f32 = 0.0,
  ): void {
    _wallBox(x, y, z, halfX, halfY, halfZ, 0.0, Mathf.sin(yaw / 2.0), 0.0, Mathf.cos(yaw / 2.0));
  }

  /** A box turned by a quaternion. */
  wallBoxTurned(
    x: f32, y: f32, z: f32, halfX: f32, halfY: f32, halfZ: f32,
    qx: f32, qy: f32, qz: f32, qw: f32,
  ): void {
    _wallBox(x, y, z, halfX, halfY, halfZ, qx, qy, qz, qw);
  }

  wallSphere(x: f32, y: f32, z: f32, radius: f32): void {
    _wallSphere(x, y, z, radius);
  }

  /** Everything within `radius` of the segment from `a` to `b`, such as a pillar. */
  wallCapsule(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32, radius: f32): void {
    _wallCapsule(ax, ay, az, bx, by, bz, radius);
  }

  clearWalls(): void {
    _wallClear();
  }

  private cast(
    shooter: i32, ox: f32, oy: f32, oz: f32, dx: f32, dy: f32, dz: f32,
    maxDistance: f32, radius: f32, ignore: i32,
  ): RayHit {
    const hit = new RayHit();
    const out = changetype<usize>(_hitScratch);
    const kind = _rewindSweep(
      shooter, ox, oy, oz, dx, dy, dz, maxDistance, radius, ignore, out,
    );
    if (kind != 0) {
      readHit(hit, out + 4);
      hit.found = kind == 1;
      hit.blocked = kind == 2;
    }
    return hit;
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

/** Handles a backend reply; `status` is `0` when none arrived. */
export type WebhookHandler = (room: Room, status: i32, body: string) => void;

/** `text` as a quoted JSON string. */
export function jsonString(text: string): string {
  let out = '"';
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c == 34) out += '\\"';
    else if (c == 92) out += "\\\\";
    else if (c < 32) out += "\\u" + c.toString(16).padStart(4, "0");
    else out += String.fromCharCode(c);
  }
  return out + '"';
}

export class RoomCtx {
  readonly log: LogCtx = new LogCtx();
  readonly rng: RngCtx = new RngCtx();
  readonly spatial: SpatialCtx = new SpatialCtx();
  readonly physics: PhysicsCtx = new PhysicsCtx();
  readonly rewind: RewindCtx = new RewindCtx();
  readonly interest: InterestCtx = new InterestCtx();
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
  private webhooks: Map<i32, WebhookHandler> = new Map<i32, WebhookHandler>();
  private nextWebhookId: i32 = 1;

  /**
   * Send `data` (JSON or text) to the backend webhook as `event`.
   * Returns `false` if webhooks are off or too many are in progress.
   */
  request(event: string, data: string = "", handler: WebhookHandler | null = null): bool {
    const id = this.nextWebhookId++;
    const e = String.UTF8.encode(event);
    const d = String.UTF8.encode(data);
    if (_webhook(id, changetype<usize>(e), e.byteLength, changetype<usize>(d), d.byteLength) == 0) {
      return false;
    }
    if (handler !== null) this.webhooks.set(id, handler);
    return true;
  }

  /** Ask the backend to store `valueJson` under `key` (event `"save"`). */
  save(key: string, valueJson: string, handler: WebhookHandler | null = null): bool {
    return this.request("save", `{"key":${jsonString(key)},"value":${valueJson}}`, handler);
  }

  /** Ask the backend for the value of `key` (event `"load"`). */
  load(key: string, handler: WebhookHandler): bool {
    return this.request("load", `{"key":${jsonString(key)}}`, handler);
  }

  /** @internal */
  _handleWebhook(id: i32, status: i32, body: string): void {
    if (this.webhooks.has(id)) {
      const handler = this.webhooks.get(id);
      this.webhooks.delete(id);
      handler(this, status, body);
    }
  }

  get roomId(): string {
    return _readHostRoomId();
  }

  use(plugin: RoomPlugin): Room {
    this.plugins.push(plugin);
    return this;
  }

  /** The matchmaking type this room was created as. */
  get roomType(): string {
    const buf = new Uint8Array(128);
    const n = _roomType(buf.dataStart, 128);
    return n > 0 ? String.UTF8.decodeUnsafe(buf.dataStart, min(n, 128)) : "";
  }

  /** A room creation option, as text. */
  option(key: string, fallback: string = ""): string {
    return _readOption(0, 0, key, fallback);
  }

  /** Publish JSON metadata with the room listing (usable in `sort_by`). */
  setMetadata(json: string): void {
    const buf = String.UTF8.encode(json);
    _setMetadata(changetype<usize>(buf), buf.byteLength);
  }

  /** Hide from listings and matchmaking; joinable by id only. */
  setPrivate(value: bool = true): void {
    _setPrivate(value ? 1 : 0);
  }

  /** Hide from listings while still being matched. */
  setUnlisted(value: bool = true): void {
    _setUnlisted(value ? 1 : 0);
  }

  /** Overridden by the transform for rooms with a `state` field. */
  _rootState(): SyncNode | null {
    return null;
  }

  onCreate(): void {}
  /** Return `false` to refuse the player; runs before `onJoin`. */
  onAuth(_client: Client): bool {
    return true;
  }
  onJoin(_client: Client): void {}
  onDrop(_client: Client): void {}
  onReconnect(_client: Client): void {}
  onTick(_tick: i32, _dt: f32): void {}
  onInput(_client: Client, _msg: Reader): void {}

  /**
   * One numbered command of a player (`room.sendCommand` on the client), before
   * `onTick`. At most one a tick arrives unless the player is catching up, so a
   * command should move the player by one tick's worth. By default it is handed
   * to `onInput`.
   */
  onCommand(client: Client, command: Reader, number: u32): void {
    this.onInput(client, command);
  }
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
    const root = this._rootState();
    if (root !== null) {
      _setRoot(root._entityId);
      root._syncAll();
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
  _dispatchCommand(id: i32, number: u32, ptr: usize, len: i32): void {
    const client = this.clients.has(id) ? this.clients.get(id) : new Client(id);
    const bytes = new Uint8Array(len);
    memory.copy(bytes.dataStart, ptr, len);
    this.onCommand(client, new Reader(bytes), number);
  }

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

// The host asks for an input buffer before every `on_input` and `on_command`. One buffer is reused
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
    const typeBuf = new Uint8Array(128);
    const typeLen = _roomType(typeBuf.dataStart, 128);
    const type = typeLen > 0 ? String.UTF8.decodeUnsafe(typeBuf.dataStart, min(typeLen, 128)) : "";
    if (_roomDefs.has(type)) {
      _activeRoom = _roomDefs.get(type)();
    } else if (_roomDefs.has(id)) {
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

export function on_auth(id: i32): i32 {
  if (_activeRoom === null) return 1;
  return (_activeRoom as Room).onAuth(new Client(id)) ? 1 : 0;
}

export function on_webhook(id: i32, status: i32, ptr: usize, len: i32): void {
  const body = len > 0 ? String.UTF8.decodeUnsafe(ptr, len) : "";
  if (_activeRoom !== null) (_activeRoom as Room)._handleWebhook(id, status, body);
}

export function on_join(id: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleJoin(id);
}

export function on_tick(tick: i32, dt: f32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._handleTick(tick, dt);
}

export function on_command(id: i32, number: u32, ptr: usize, len: i32): void {
  if (_activeRoom !== null) (_activeRoom as Room)._dispatchCommand(id, number, ptr, len);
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
