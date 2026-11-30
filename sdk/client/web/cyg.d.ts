export function loadCygWasm(wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer): Promise<WebAssembly.Exports>;

export type Unsubscribe = () => void;

export interface EntityView {
  readonly id: number;
  [field: string]: any;
  onChange(cb: (entity: EntityView) => void): Unsubscribe;
  listen(field: string, cb: (value: any, previous: any) => void, immediate?: boolean): Unsubscribe;
}

export interface EntityCollection extends Map<number, EntityView> {
  onAdd(cb: (entity: EntityView, id: number) => void, triggerExisting?: boolean): Unsubscribe;
  onRemove(cb: (entity: EntityView, id: number) => void): Unsubscribe;
}

export class MapView<V = any> extends Map<string, V> {
  onAdd(cb: (value: V, key: string) => void, triggerExisting?: boolean): Unsubscribe;
  onRemove(cb: (value: V, key: string) => void): Unsubscribe;
  onChange(cb: (value: V, key: string) => void): Unsubscribe;
}

export class ArrayView<V = any> extends Array<V> {
  onAdd(cb: (value: V, index: number) => void, triggerExisting?: boolean): Unsubscribe;
  onRemove(cb: (value: V, index: number) => void): Unsubscribe;
  onChange(cb: (value: V, index: number) => void): Unsubscribe;
}

export type EntityViewOf<T> = {
  readonly id: number;
  onChange(cb: (entity: EntityViewOf<T>) => void): Unsubscribe;
  listen<K extends keyof T & string>(
    field: K,
    cb: (value: T[K], previous: T[K] | undefined) => void,
    immediate?: boolean,
  ): Unsubscribe;
} & {
  readonly [K in keyof T]: StateFieldView<T[K]>;
};

export type StateFieldView<F> =
  0 extends 1 & F ? any :
  F extends MapView<infer V> ? MapView<0 extends 1 & V ? any : V extends Record<string, any> ? EntityViewOf<V> : V> :
  F extends ArrayView<infer V> ? ArrayView<0 extends 1 & V ? any : V extends Record<string, any> ? EntityViewOf<V> : V> :
  F extends Record<string, any> ? EntityViewOf<F> :
  F;

export interface RoomStateBase<S = any> {
  readonly entities: EntityCollection;
  getF32(entityId: number, field: string): number | undefined;
  getI32(entityId: number, field: string): number | undefined;
  getStr(entityId: number, field: string): string | undefined;
  listen<K extends (0 extends 1 & S ? string : keyof S & string)>(
    field: K,
    cb: (
      value: 0 extends 1 & S ? any : K extends keyof S ? S[K] : any,
      previous: 0 extends 1 & S ? any : (K extends keyof S ? S[K] : any) | undefined,
    ) => void,
    immediate?: boolean,
  ): Unsubscribe;
  onChange(cb: (state: 0 extends 1 & S ? EntityView : EntityViewOf<S>) => void): Unsubscribe;
}

export type RoomState<S = any> = 0 extends 1 & S
  ? RoomStateBase<any> & Record<string, any>
  : RoomStateBase<S> & { readonly [K in keyof S]: StateFieldView<S[K]> };

export interface ReconnectionOptions {
  enabled?: boolean;
  maxRetries?: number;
  minDelayMs?: number;
  maxDelayMs?: number;
}

export interface ClientOptions {
  reconnection?: ReconnectionOptions;
  createSocket?: (url: string) => WebSocket;
}

export interface SeatReservation {
  roomId?: string;
  room?: string;
  roomType?: string;
  wsPort?: number;
  /** For native clients; the web SDK uses the WebSocket port. */
  udpPort?: number;
  wsPath?: string;
  seatToken?: string;
}

export interface RoomListing {
  id: string;
  variant: string;
  clients: number;
  maxClients: number;
  locked: boolean;
  metadata: any;
}

export interface InterpolationRule {
  /** The field is an angle, in these units or with this full turn. */
  angle?: "degrees" | "radians" | number;
  /** A change larger than this is a teleport, shown at once. */
  snap?: number;
}

/** What `options.world` of `predictWasm` is called with, once per input. */
export interface PredictWorldContext {
  /** The number the command will receive. */
  seq: number;
  entity: number;
  serverTime: number | undefined;
  tick: number | undefined;
}

/** A frozen world: raw bytes (a hand-written `PredictWorld`) or an object encoded by the module's schema. */
export type WorldSnapshot = Uint8Array | Record<string, unknown>;

export interface Prediction<S = Record<string, number>, W = WorldSnapshot> {
  /**
   * Send this tick's command and apply it at once; its number, if sent. With a
   * world-aware module, `options.world` overrides the getter for this command. The
   * snapshot is frozen with the command and replayed unchanged on every rollback.
   */
  command(data?: string | Uint8Array | Record<string, any>, options?: { world?: W }): number | undefined;
  /** Commands whose frozen world is still held (until the server answers them). */
  readonly pendingWorlds: number;
  /** The exact prediction. */
  readonly state: S | undefined;
  /** What to draw: the prediction with corrections eased in. */
  view(dt?: number): S | undefined;
  stop(): void;
}

export class Room<S = any> {
  readonly name: string;
  readonly roomId: string;
  readonly sessionId: string;
  readonly reconnectionToken: string;
  readonly state: RoomState<S>;
  /** Typed input encoder Proxy populated from `__input_schema` sent on join. */
  readonly input: MessageCodec;
  /** The server's clock in milliseconds, once estimated. */
  readonly serverTime: number | undefined;
  /** The server's ticks a second, once seated. */
  readonly tickRate: number | undefined;
  /** The round trip behind the clock estimate, in milliseconds. */
  readonly clockRoundTrip: number | undefined;
  /** Server tick and time of the newest synced state received. */
  readonly stateTime: { tick: number; serverTime: number } | undefined;
  /** Predict the player's own entity with the room's movement rules. */
  predict(
    entity: EntityView | number,
    fields: string | string[] | Record<string, InterpolationRule | true>,
    step: (state: Record<string, number>, command: Uint8Array) => Record<string, number> | void,
    /** `betweenTicks`: draw smoothly between commands, up to a tick later. */
    options?: { smoothing?: number; betweenTicks?: boolean },
  ): Prediction;
  /** Predict the player's own entity using a shared Rust `#[predict_step]` WASM module. */
  predictWasm(
    entity: EntityView | number,
    wasmUrlOrBytes: string | URL | Uint8Array | ArrayBuffer | WebAssembly.Module | WebAssembly.Instance,
    options?: {
      fields?: string | string[] | Record<string, InterpolationRule | true>;
      smoothing?: number;
      betweenTicks?: boolean;
      /**
       * Required by a 3-argument `#[predict_step]` (one taking `&World`): called once
       * per input, before it is applied, for the snapshot it is predicted in.
       */
      world?: (ctx: PredictWorldContext) => WorldSnapshot;
      /** Throws if the module's `cyg_world_schema_version()` differs (a stale `.wasm`). */
      worldVersion?: number;
    },
  ): Promise<Prediction>;
  /** Optimistically spawn a local entity and return its stable `localId`. */
  spawnPredict(options?: {
    kind?: number;
    token?: number | bigint;
    pos?: [number, number, number];
    vel?: [number, number, number];
  }): number;
  /** Correlate an incoming server entity with a pending local spawn. */
  confirmSpawn(
    serverEntityId: number,
    options?: { kind?: number; token?: number | bigint; serverBornMs?: number },
  ): number;
  /** Advance unconfirmed local spawns kinematically and prune expired mispredicts. */
  tickSpawns(dtSec: number, nowMs?: number): void;
  /** Current `[x, y, z]` of a predicted spawn, or null if not found. */
  spawnPos(localId: number): [number, number, number] | null;
  /** Correlated server entity id for `localId`, or null if pending/missing. */
  spawnServerId(localId: number): number | null;
  /** Predict an optimistic event (`true` if newly inserted, `false` if duplicate). */
  predictEvent(
    channelId: number,
    options?: { key?: number | bigint; simBorn?: boolean; graceTicks?: number },
  ): boolean;
  /** Confirm a pending predicted event (or oldest in channel if `key` omitted). */
  confirmEvent(channelId: number, key?: number | bigint): boolean;
  /** Explicitly reject a pending predicted event. */
  rejectEvent(channelId: number, key?: number | bigint): boolean;
  /** Expire UI-born predicted events whose TTL elapsed. */
  tickPredictedEvents(nowMs?: number): void;
  /** Whether a predicted event is currently pending. */
  hasPredictedEvent(channelId: number, key?: number | bigint): boolean;
  /** Classify rolling reconcile drift (`"matched" | "jitter" | "diverging"`). */
  driftStatus(tolerance?: number): "matched" | "jitter" | "diverging";
  /** Rolling reconcile drift `{ ema, peak }` metrics. */
  driftMetrics(): { ema: number; peak: number } | null;
  /** Dead-reckon a numeric field forward up to `maxExtrapMs` past the newest sample. */
  reckon(entity: EntityView | number, field: string, time?: number, maxExtrapMs?: number): number | undefined;
  /** Bind `(entity, field)` to the composite `SimReconciler`. */
  simBind(entity: EntityView | number, field: string, options?: { angle?: number; snap?: number }): boolean;
  /** Clear all composite `SimReconciler` bindings. */
  simClear(): void;
  /** Render pose array for the composite `SimReconciler`. */
  simView(dt?: number, rate?: number): number[] | null;
  /** Authoritative composite pose and its revision, or `null` until known. */
  simServer(): { values: number[]; revision: number } | null;
  /** Fold a new authoritative pose into the composite reconciler. */
  simCorrect(values: ArrayLike<number>): void;
  /** Advance the composite reconciler's predicted pose. */
  simAdvance(values: ArrayLike<number>): void;
  /** Smooth synced numbers; the view delay is reported to the server. */
  interpolate(
    fields: string | string[] | Record<string, InterpolationRule | true>,
    /** `curved`: follow curves between updates instead of straight lines. */
    options?: { delay?: number; extrapolate?: number; curved?: boolean },
  ): void;
  /** The server time to draw this frame, once the server's clock is known. */
  readonly renderTime: number | undefined;
  /** A numeric field as it should be drawn at `time` (default: this frame). */
  sample(entity: EntityView | number, field: string, time?: number): number | undefined;
  static create<S = any>(name: string, ws: WebSocket | null, wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer): Promise<Room<S>>;
  onMessage(type: string, cb: (data: any, raw: Uint8Array) => void): Unsubscribe;
  /** Subscribe to a `#[derive(CygMessage)]` event variant by name. */
  onEvent<T = any>(name: string, cb: (value: T) => void): Unsubscribe;
  /** Subscribe to all `#[derive(CygMessage)]` events as `{ type, ...fields }`. */
  onAnyEvent(cb: (event: { type: string; [field: string]: any }) => void): Unsubscribe;
  onStateChange(cb: (state: RoomState<S>) => void): Unsubscribe;
  /**
   * Fires for every stamped state packet (the host stamps all Rust `sync*` frames) and
   * every `sync_timed` frame: `inputSeq` is the last command the server acknowledged
   * (0 if none), `payload` the state bytes.
   */
  onTimedState(cb: (serverMs: number, inputSeq: number, payload: Uint8Array) => void): Unsubscribe;
  onLeave(cb: (code: number) => void): Unsubscribe;
  onDrop(cb: (code: number) => void): Unsubscribe;
  onReconnect(cb: () => void): Unsubscribe;
  send(type: string, data?: string | Uint8Array | Record<string, any>): void;
  /** Send a byte-by-byte synced enum message built with `defineMessage`. */
  sendEnum(bytes: Uint8Array | number[]): void;
  /** Subscribe to byte-by-byte synced enum messages (`codec` from `defineMessage`, or a spec). */
  onEnum<T = any>(codec: MessageCodec | MessageSpec, cb: (msg: T) => void): Unsubscribe;
  sendInput(bytes: Uint8Array, reliable?: boolean, tick?: number): void;
  ping(cb: (milliseconds: number) => void): void;
  /** This client tick's command (at most 128 bytes); its number, if sent. */
  sendCommand(data?: string | Uint8Array | Record<string, any>): number | undefined;
  /** Commands the server has not acknowledged, oldest first. */
  readonly pendingCommands: { number: number; data: Uint8Array }[];
  readonly lastCommandAck: { number: number; tick: number } | undefined;
  /** The state of server tick `tick` reflects commands up to `number`. */
  onCommandAck(cb: (number: number, tick: number) => void): Unsubscribe;
  predictInput(seq: number, dx: number, dy: number, dz?: number, dt?: number): void;
  stepVisual(dt: number, decayRate?: number): [number, number, number];
  pushRemoteSnapshot(entityId: number, serverMs: number, x: number, y: number, z?: number): void;
  sampleRemote(entityId: number, renderMs: number): [number, number, number] | null;
  handlePacket(bytes: Uint8Array): void;
  reconnect(): Promise<Room<S>>;
  /** Leave the room; `onLeave` then reports the close code. */
  leave(consented?: boolean): void;
}

/** Needs the wasm module: `await loadCygWasm()` first. */
export function seatWsUrl(baseWsUrl: string, seat?: SeatReservation | null): string;

export interface AuthError extends Error {
  readonly code: number;
}

/** Raised by matchmaking HTTP failures: `matchmake failed (status): body`. */
export interface MatchmakeError extends Error {
  readonly status: number;
}

export class Client {
  readonly auth: { token: string | null };
  constructor(url: string, wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer, options?: ClientOptions);
  joinOrCreate<S = any>(roomName: string, options?: Record<string, any>): Promise<Room<S>>;
  create<S = any>(roomName: string, options?: Record<string, any>): Promise<Room<S>>;
  join<S = any>(roomName: string, options?: Record<string, any>): Promise<Room<S>>;
  joinById<S = any>(roomId: string, options?: Record<string, any>): Promise<Room<S>>;
  getAvailableRooms(type?: string): Promise<RoomListing[]>;
  consumeSeatReservation<S = any>(seat: SeatReservation): Promise<Room<S>>;
  reconnect<S = any>(reconnectionToken: string): Promise<Room<S>>;
}

export type WireType =
  | "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64"
  | "f32" | "f64" | "bool" | "vec2" | "vec3" | "string";
export type MessageSpec =
  | Record<string, Array<[string, WireType]>>
  | Array<[string, Array<[string, WireType]>]>;
export type MessageCodec = {
  [variant: string]: any;
  decode(raw: Uint8Array | ArrayBuffer | number[]): ({ type: string } & Record<string, any>) | null;
};
export function defineMessage(spec: MessageSpec): MessageCodec;
export function defineInput(spec: MessageSpec): MessageCodec;

export function stubImports(module: WebAssembly.Module, opts?: { trap?: boolean }): WebAssembly.Imports;
export function instantiateGameWasm(
  source: BufferSource | WebAssembly.Module,
  opts?: { digest?: string; trap?: boolean },
): Promise<WebAssembly.Instance>;
export function clearWasmModuleCache(): void;
