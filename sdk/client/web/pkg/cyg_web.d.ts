/* tslint:disable */
/* eslint-disable */

export class Client {
    free(): void;
    [Symbol.dispose](): void;
    consumeSeatReservation(reservation: any): Promise<Room>;
    create(room_name: string, options_json?: string | null): Promise<Room>;
    getAvailableRooms(room_name?: string | null): Promise<any>;
    joinById(room_id: string, options_json?: string | null): Promise<Room>;
    joinLobby(room_name?: string | null, options_json?: string | null): Promise<Lobby>;
    joinOrCreate(room_name: string, options_json?: string | null): Promise<Room>;
    join(room_name: string, options_json?: string | null): Promise<Room>;
    constructor(base_url: string);
    reconnect(reconnection_token: string): Promise<Room>;
    setAuthToken(token?: string | null): void;
    /**
     * STUN/TURN URLs for WebRTC (none by default: host candidates only).
     */
    setIceServers(urls: string[]): void;
    /**
     * `"auto"` (default: WebRTC data channels, falling back to the WebSocket), `"webrtc"` (no
     * fallback) or `"ws"`. A reconnect after a drop always uses the WebSocket.
     */
    setTransport(mode: string): void;
    readonly transport: string;
}

/**
 * A synced `MapSchema` / `ArraySchema` (the nested collections of an entity).
 */
export class CollectionView {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * `[[key, value], ...]`.
     */
    entries(): Array<any>;
    /**
     * The value at a map key or array index; a nested entity or collection is a view.
     */
    get(key: any): any;
    has(key: any): boolean;
    /**
     * Map keys (strings) or array indices (numbers).
     */
    keys(): Array<any>;
    values(): Array<any>;
    readonly id: number;
    /**
     * `"map"` or `"array"`.
     */
    readonly kind: string;
    readonly size: number;
}

export class EntityView {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * The nested `MapSchema` / `ArraySchema` in `field`, if it is one.
     */
    collection(field: string): CollectionView | undefined;
    /**
     * Binary snapshot of this entity for zero-marshaling hot-path reads.
     */
    dump(): Uint8Array | undefined;
    /**
     * The nested entity in `field`, if it is one.
     */
    entity(field: string): EntityView | undefined;
    getBool(field: string): boolean | undefined;
    getF32(field: string): number | undefined;
    getI32(field: string): number | undefined;
    getStr(field: string): string;
    /**
     * Any field as JS (`undefined` if unset); a nested entity or collection is a view.
     */
    get(field: string): any;
    listen(field: string, cb: Function): void;
    readonly id: number;
}

export class Lobby {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    leave(consented?: boolean | null): void;
    onAdd(cb: Function): void;
    onDrop(cb: Function): Function;
    onLeave(cb: Function): Function;
    onReconnect(cb: Function): Function;
    onRemove(cb: Function): void;
    onRooms(cb: Function): void;
    onUpdate(cb: Function): void;
    readonly roomId: string;
    readonly rooms: Array<any>;
}

export class Prediction {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Send this tick's command and apply it at once; its number, if sent. With a
     * world-aware module `world` (bytes or an object) overrides `options.world` for
     * this command; the snapshot is frozen with it and replayed unchanged.
     */
    command(data: Uint8Array | number[], world: any): number | undefined;
    view(dt_sec?: number | null, correction_rate?: number | null): Float32Array;
    /**
     * The predicted field names in `view()` slot order: the module's own (`cyg_fields`) when
     * `predictWasm` was given none.
     */
    readonly fields: string[];
    /**
     * Commands whose frozen world is still held (until the server answers them).
     */
    readonly pendingWorlds: number;
}

export class Room {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Confirm `(channel, key)`, or the oldest of the channel when `key` is omitted.
     */
    confirmEvent(channel_id: number, key: any): boolean;
    /**
     * Link a predicted spawn to the server's entity: by `token` when given, else
     * the oldest of `kind`. Returns the local id, or `undefined` if none matched.
     */
    confirmSpawn(server_entity_id: number, options: any): number | undefined;
    /**
     * Rolling prediction drift `{ ema, peak }`.
     */
    driftMetrics(): any;
    driftStatus(tolerance?: number | null): string;
    hasPredictedEvent(channel_id: number, key: any): boolean;
    /**
     * `fields`: a name, a list, or `{ name: true | { angle: "degrees" | "radians" | turn, snap } }`.
     * `options`: `{ delay = 100, extrapolate = 100, curved = false }`, or (legacy)
     * a delay in milliseconds with `curved` as the third argument.
     */
    interpolate(fields: any, options: any, curved?: boolean | null): void;
    leave(consented?: boolean | null): void;
    onAnyEvent(cb: Function): void;
    onCommandAck(cb: Function): void;
    /**
     * Register `cb` for connection-lost events; the returned function unsubscribes it.
     */
    onDrop(cb: Function): Function;
    onEnum(cb: Function): void;
    onEvent(name: string, cb: Function): void;
    /**
     * Register `cb` for the final leave (close code); the returned function unsubscribes it.
     */
    onLeave(cb: Function): Function;
    onMessage(kind: string, cb: Function): void;
    /**
     * Register `cb` for reconnect events; the returned function unsubscribes it.
     */
    onReconnect(cb: Function): Function;
    onStateChange(cb: Function): void;
    onTimedState(cb: Function): void;
    ping(cb: Function): void;
    /**
     * `{ key = 0, simBorn = true, graceTicks = 0 }`; `false` if already pending.
     */
    predictEvent(channel_id: number, options: any): boolean;
    predictWasm(entity_id: number, arg2: any, arg3?: any | null): Promise<Prediction>;
    predict(entity_id: number, fields: any, step_fn: Function): Prediction;
    /**
     * Dead-reckon `field` of `entity` (id or view) to `time` (default `renderTime`),
     * extrapolating at most `maxExtrapMs` (100) past the newest sample.
     */
    reckon(entity: any, field: string, time?: number | null, max_extrap_ms?: number | null): number | undefined;
    reconnect(): Promise<void>;
    rejectEvent(channel_id: number, key: any): boolean;
    sample(entity_id: number, field: string, time?: number | null): number | undefined;
    sendCommand(data: Uint8Array | number[]): number | undefined;
    sendEnum(data: Uint8Array | number[]): void;
    /**
     * Send raw input bytes (`reliable` defaults to false, `tick` to 0).
     */
    sendInput(bytes: Uint8Array | number[], reliable?: boolean | null, tick?: number | null): void;
    send(kind: string, data: any): void;
    /**
     * The server-message schema JSON the client was generated from (`SERVER_SCHEMA` in `cyg.gen.ts`): names
     * the `i64` / `u64` fields of the JSON events, which are delivered as exact `bigint`s.
     */
    setEventSchema(schema_json: string): void;
    simAdvance(values: Float32Array | number[]): void;
    /**
     * Bind `(entity, field)` to the composite sim reconciler. `options`: `{ angle, snap }`
     * (`angle`: `"degrees" | "radians" | <full turn>`).
     */
    simBind(entity: any, field: string, options: any): boolean;
    simClear(): void;
    simCorrect(values: Float32Array | number[]): void;
    /**
     * Authoritative composite pose `{ values, revision }`, or `null` until known.
     */
    simServer(): any;
    /**
     * Render pose of the composite reconciler after `dt` seconds (default 0.016),
     * decaying offsets at `rate` per second (default 12); `null` if nothing is bound.
     */
    simView(dt?: number | null, rate?: number | null): any;
    spawnCount(): number;
    /**
     * `[x, y, z]` of a predicted spawn, or `null`.
     */
    spawnPos(local_id: number): any;
    /**
     * `{ kind = 0, token = 0, pos = [0,0,0], vel = [0,0,0] }` -> local id.
     */
    spawnPredict(options: any): number;
    /**
     * The server entity a predicted spawn was confirmed as, or `null`.
     */
    spawnServerId(local_id: number): number | undefined;
    tickPredictedEvents(): void;
    tickSpawns(dt_sec: number): void;
    readonly clockRoundTrip: number | undefined;
    readonly input: any;
    /**
     * `{ number, tick }` of the latest acknowledged command, or `undefined`.
     */
    readonly lastCommandAck: any;
    readonly msg: any;
    readonly pendingCommands: Array<any>;
    /**
     * URL of the prediction wasm the server announced when it seated us, if it announced one.
     */
    readonly predictWasmUrl: string;
    readonly reconnectionToken: string;
    readonly renderTime: number | undefined;
    readonly roomId: string;
    /**
     * Commands the server has not acknowledged, oldest first: `[{ number, data }]`.
     * FNV-1a 64 hashes (16 hex digits) of the schema texts the server announced so far, by part:
     * `{ msg?, server?, input? }`. The generated client compares them with its own `SCHEMA_HASHES`.
     */
    readonly schemaHashes: any;
    readonly serverTime: number | undefined;
    readonly sessionId: string;
    readonly stateTime: any;
    readonly state: RoomState;
    /**
     * The server's ticks a second, once seated.
     */
    readonly tickRate: number | undefined;
    /**
     * What carries this room right now: `"webrtc"`, `"ws"`, or `"none"` while connecting.
     */
    readonly transport: string;
}

export class RoomState {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * The synced collection `id` (a `MapSchema` / `ArraySchema`), if there is one.
     */
    collection(id: number): CollectionView | undefined;
    entityIds(): Int32Array;
    entity(id: number): EntityView | undefined;
    onAdd(cb: Function, fire_existing?: boolean | null): void;
    onRemove(cb: Function): void;
    readonly entityCount: number;
    /**
     * The id of the room's root node, once the server set one.
     */
    readonly rootId: number | undefined;
}

/**
 * The local clock `Room` stamps everything with (`serverTime`, `renderTime`, pings): monotonic
 * milliseconds with sub-millisecond resolution. Read it to share the SDK's timebase.
 */
export function nowMs(): number;

/**
 * WebSocket URL for a seat reservation `{ wsPort, wsPath, seatToken }`, as `cyg.js`'s `seatWsUrl`.
 */
export function seatWsUrl(base_ws_url: string, seat: any): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_client_free: (a: number, b: number) => void;
    readonly __wbg_collectionview_free: (a: number, b: number) => void;
    readonly __wbg_entityview_free: (a: number, b: number) => void;
    readonly __wbg_lobby_free: (a: number, b: number) => void;
    readonly __wbg_prediction_free: (a: number, b: number) => void;
    readonly __wbg_room_free: (a: number, b: number) => void;
    readonly __wbg_roomstate_free: (a: number, b: number) => void;
    readonly client_consumeSeatReservation: (a: number, b: any) => any;
    readonly client_create: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly client_getAvailableRooms: (a: number, b: number, c: number) => any;
    readonly client_join: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly client_joinById: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly client_joinLobby: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly client_joinOrCreate: (a: number, b: number, c: number, d: number, e: number) => any;
    readonly client_new: (a: number, b: number) => number;
    readonly client_reconnect: (a: number, b: number, c: number) => any;
    readonly client_setAuthToken: (a: number, b: number, c: number) => void;
    readonly client_setIceServers: (a: number, b: number, c: number) => void;
    readonly client_setTransport: (a: number, b: number, c: number, d: number) => void;
    readonly client_transport: (a: number, b: number) => void;
    readonly collectionview_entries: (a: number) => any;
    readonly collectionview_get: (a: number, b: any) => any;
    readonly collectionview_has: (a: number, b: any) => number;
    readonly collectionview_id: (a: number) => number;
    readonly collectionview_keys: (a: number) => any;
    readonly collectionview_kind: (a: number, b: number) => void;
    readonly collectionview_size: (a: number) => number;
    readonly collectionview_values: (a: number) => any;
    readonly entityview_collection: (a: number, b: number, c: number) => number;
    readonly entityview_dump: (a: number, b: number) => void;
    readonly entityview_entity: (a: number, b: number, c: number) => number;
    readonly entityview_get: (a: number, b: number, c: number) => any;
    readonly entityview_getBool: (a: number, b: number, c: number) => number;
    readonly entityview_getF32: (a: number, b: number, c: number) => number;
    readonly entityview_getI32: (a: number, b: number, c: number) => number;
    readonly entityview_getStr: (a: number, b: number, c: number, d: number) => void;
    readonly entityview_id: (a: number) => number;
    readonly entityview_listen: (a: number, b: number, c: number, d: any) => void;
    readonly lobby_leave: (a: number, b: number) => void;
    readonly lobby_onAdd: (a: number, b: any) => void;
    readonly lobby_onDrop: (a: number, b: any) => any;
    readonly lobby_onLeave: (a: number, b: any) => any;
    readonly lobby_onReconnect: (a: number, b: any) => any;
    readonly lobby_onRemove: (a: number, b: any) => void;
    readonly lobby_onRooms: (a: number, b: any) => void;
    readonly lobby_onUpdate: (a: number, b: any) => void;
    readonly lobby_roomId: (a: number, b: number) => void;
    readonly lobby_rooms: (a: number) => any;
    readonly nowMs: () => number;
    readonly prediction_command: (a: number, b: number, c: number, d: number, e: any) => void;
    readonly prediction_fields: (a: number, b: number) => void;
    readonly prediction_pendingWorlds: (a: number) => number;
    readonly prediction_view: (a: number, b: number, c: number) => any;
    readonly room_clockRoundTrip: (a: number, b: number) => void;
    readonly room_confirmEvent: (a: number, b: number, c: any) => number;
    readonly room_confirmSpawn: (a: number, b: number, c: any) => number;
    readonly room_driftMetrics: (a: number) => any;
    readonly room_driftStatus: (a: number, b: number, c: number) => void;
    readonly room_hasPredictedEvent: (a: number, b: number, c: any) => number;
    readonly room_input: (a: number) => any;
    readonly room_interpolate: (a: number, b: number, c: any, d: any, e: number) => void;
    readonly room_lastCommandAck: (a: number) => any;
    readonly room_leave: (a: number, b: number) => void;
    readonly room_msg: (a: number) => any;
    readonly room_onAnyEvent: (a: number, b: any) => void;
    readonly room_onCommandAck: (a: number, b: any) => void;
    readonly room_onDrop: (a: number, b: any) => any;
    readonly room_onEnum: (a: number, b: any) => void;
    readonly room_onEvent: (a: number, b: number, c: number, d: any) => void;
    readonly room_onLeave: (a: number, b: any) => any;
    readonly room_onMessage: (a: number, b: number, c: number, d: any) => void;
    readonly room_onReconnect: (a: number, b: any) => any;
    readonly room_onStateChange: (a: number, b: any) => void;
    readonly room_onTimedState: (a: number, b: any) => void;
    readonly room_pendingCommands: (a: number) => any;
    readonly room_ping: (a: number, b: any) => void;
    readonly room_predict: (a: number, b: number, c: number, d: any, e: any) => void;
    readonly room_predictEvent: (a: number, b: number, c: any) => number;
    readonly room_predictWasm: (a: number, b: number, c: any, d: number) => any;
    readonly room_predictWasmUrl: (a: number, b: number) => void;
    readonly room_reckon: (a: number, b: any, c: number, d: number, e: number, f: number, g: number, h: number) => number;
    readonly room_reconnect: (a: number) => any;
    readonly room_reconnectionToken: (a: number, b: number) => void;
    readonly room_rejectEvent: (a: number, b: number, c: any) => number;
    readonly room_renderTime: (a: number, b: number) => void;
    readonly room_roomId: (a: number, b: number) => void;
    readonly room_sample: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly room_schemaHashes: (a: number) => any;
    readonly room_send: (a: number, b: number, c: number, d: any) => void;
    readonly room_sendCommand: (a: number, b: number, c: number) => number;
    readonly room_sendEnum: (a: number, b: number, c: number) => void;
    readonly room_sendInput: (a: number, b: number, c: number, d: number, e: number) => void;
    readonly room_serverTime: (a: number, b: number) => void;
    readonly room_sessionId: (a: number, b: number) => void;
    readonly room_setEventSchema: (a: number, b: number, c: number) => void;
    readonly room_simAdvance: (a: number, b: number, c: number) => void;
    readonly room_simBind: (a: number, b: any, c: number, d: number, e: any) => number;
    readonly room_simClear: (a: number) => void;
    readonly room_simCorrect: (a: number, b: number, c: number) => void;
    readonly room_simServer: (a: number) => any;
    readonly room_simView: (a: number, b: number, c: number) => any;
    readonly room_spawnCount: (a: number) => number;
    readonly room_spawnPos: (a: number, b: number) => any;
    readonly room_spawnPredict: (a: number, b: any) => number;
    readonly room_spawnServerId: (a: number, b: number) => number;
    readonly room_state: (a: number) => number;
    readonly room_stateTime: (a: number) => any;
    readonly room_tickPredictedEvents: (a: number) => void;
    readonly room_tickRate: (a: number) => number;
    readonly room_tickSpawns: (a: number, b: number) => void;
    readonly room_transport: (a: number, b: number) => void;
    readonly roomstate_collection: (a: number, b: number) => number;
    readonly roomstate_entity: (a: number, b: number) => number;
    readonly roomstate_entityCount: (a: number) => number;
    readonly roomstate_entityIds: (a: number, b: number) => void;
    readonly roomstate_onAdd: (a: number, b: any, c: number) => void;
    readonly roomstate_onRemove: (a: number, b: any) => void;
    readonly roomstate_rootId: (a: number) => number;
    readonly seatWsUrl: (a: number, b: number, c: number, d: any) => void;
    readonly cyg_client_alloc: (a: number) => number;
    readonly cyg_client_begin_resync: (a: number) => void;
    readonly cyg_client_dealloc: (a: number, b: number) => void;
    readonly cyg_client_free: (a: number) => void;
    readonly cyg_client_matchmake_path: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_new: () => number;
    readonly cyg_client_reconnect_room_id: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_rooms_path: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_seat_url: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly cyg_client_take_changes: (a: number, b: number, c: number) => number;
    readonly cyg_client_track_changes: (a: number) => void;
    readonly cyg_client_interpolate: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_reckon_f32: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_render_time: (a: number, b: number) => number;
    readonly cyg_client_sample: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_set_interpolation: (a: number, b: number, c: number) => void;
    readonly cyg_client_set_interpolation_curve: (a: number, b: number) => void;
    readonly cyg_client_collection_ids: (a: number, b: number, c: number) => number;
    readonly cyg_client_dump_collection: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_dump_entity: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_entity_ids: (a: number, b: number, c: number) => number;
    readonly cyg_client_feed_packet: (a: number, b: number, c: number) => void;
    readonly cyg_client_get_bool: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_f32: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_i32: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_str: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_link_ok: (a: number) => number;
    readonly cyg_client_pending_events: (a: number) => number;
    readonly cyg_client_pop_event: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly cyg_client_root: (a: number) => number;
    readonly cyg_client_schema_desc: (a: number, b: number, c: number) => number;
    readonly cyg_client_session_closed: (a: number, b: number, c: number) => void;
    readonly cyg_client_session_deadline: (a: number) => number;
    readonly cyg_client_session_hold: (a: number, b: number, c: number) => number;
    readonly cyg_client_session_holding: (a: number) => number;
    readonly cyg_client_session_leave: (a: number, b: number) => void;
    readonly cyg_client_session_poll: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_session_reconnect: (a: number, b: number) => number;
    readonly cyg_client_session_start: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => void;
    readonly cyg_client_session_tick: (a: number, b: number) => void;
    readonly cyg_client_clock_ping: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_clock_round_trip: (a: number) => number;
    readonly cyg_client_command: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_command_ack: (a: number, b: number, c: number) => number;
    readonly cyg_client_command_ctx: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => number;
    readonly cyg_client_correct_prediction: (a: number, b: number, c: number) => void;
    readonly cyg_client_drift_metrics: (a: number, b: number, c: number) => number;
    readonly cyg_client_drift_status: (a: number, b: number) => number;
    readonly cyg_client_encode_input: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => number;
    readonly cyg_client_encode_msg: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => number;
    readonly cyg_client_encode_ping: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_event_confirm: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_confirm_channel: (a: number, b: number) => number;
    readonly cyg_client_event_has: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_predict: (a: number, b: number, c: bigint, d: number, e: number) => number;
    readonly cyg_client_event_reject: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_tick: (a: number, b: number) => void;
    readonly cyg_client_interp_push: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly cyg_client_interp_sample: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_last_command: (a: number) => number;
    readonly cyg_client_pending_command: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_pending_command_count: (a: number) => number;
    readonly cyg_client_pending_command_ctx: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_predict: (a: number, b: number) => void;
    readonly cyg_client_predict_field: (a: number, b: number, c: number, d: number, e: number) => void;
    readonly cyg_client_predict_input: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly cyg_client_predicted: (a: number, b: number, c: number) => number;
    readonly cyg_client_prediction_server: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_prediction_view: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_prediction_view_between: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_reconcile: (a: number, b: number, c: number, d: number, e: number) => void;
    readonly cyg_client_resend_commands: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_server_time: (a: number, b: number) => number;
    readonly cyg_client_set_command_redundancy: (a: number, b: number) => void;
    readonly cyg_client_set_predicted: (a: number, b: number, c: number) => void;
    readonly cyg_client_set_time: (a: number, b: number) => void;
    readonly cyg_client_sim_advance: (a: number, b: number, c: number) => void;
    readonly cyg_client_sim_bind: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_sim_clear: (a: number) => void;
    readonly cyg_client_sim_correct: (a: number, b: number, c: number) => void;
    readonly cyg_client_sim_server: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_sim_view: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_spawn_confirm_fifo: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_spawn_confirm_token: (a: number, b: bigint, c: number, d: number) => number;
    readonly cyg_client_spawn_count: (a: number) => number;
    readonly cyg_client_spawn_pos: (a: number, b: number, c: number) => number;
    readonly cyg_client_spawn_predict: (a: number, b: number, c: bigint, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly cyg_client_spawn_server_id: (a: number, b: number) => number;
    readonly cyg_client_spawn_tick: (a: number, b: number, c: number) => void;
    readonly cyg_client_state_time: (a: number, b: number, c: number) => number;
    readonly cyg_client_step_visual: (a: number, b: number, c: number, d: number) => void;
    readonly cyg_client_stop_predicting: (a: number) => void;
    readonly cyg_client_tick_rate: (a: number) => number;
    readonly __wasm_bindgen_func_elem_481: (a: number, b: number, c: any, d: any, e: any) => any;
    readonly __wasm_bindgen_func_elem_1905: (a: number, b: number, c: number, d: any) => void;
    readonly __wasm_bindgen_func_elem_1907: (a: number, b: number, c: any, d: any) => void;
    readonly __wasm_bindgen_func_elem_479: (a: number, b: number, c: any) => any;
    readonly __wasm_bindgen_func_elem_480: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_480_117: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_480_118: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_480_119: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_478: (a: number, b: number) => void;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_export: (a: number, b: number) => number;
    readonly __wbindgen_export2: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_export3: (a: number, b: number, c: number) => void;
    readonly __wbindgen_export4: (a: number) => void;
    readonly __wbindgen_export5: () => number;
    readonly __wbindgen_export6: (a: number, b: number) => void;
    readonly __wbindgen_export7: (a: number, b: number) => void;
    readonly __wbindgen_add_to_stack_pointer: (a: number) => number;
    readonly __wbindgen_export8: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
