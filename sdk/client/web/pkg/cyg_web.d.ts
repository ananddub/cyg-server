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
}

export class EntityView {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Binary snapshot of this entity for zero-marshaling hot-path reads.
     */
    dump(): Uint8Array | undefined;
    getBool(field: string): boolean | undefined;
    getF32(field: string): number | undefined;
    getI32(field: string): number | undefined;
    getStr(field: string): string | undefined;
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
    command(data: Uint8Array | number[]): number | undefined;
    view(dt_sec?: number | null, correction_rate?: number | null): Float32Array;
}

export class Room {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    driftStatus(tolerance?: number | null): string;
    interpolate(field: string, delay_ms?: number | null, curved?: boolean | null): void;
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
    predictWasm(entity_id: number, arg2: any, arg3?: any | null): Promise<Prediction>;
    predict(entity_id: number, fields: string[], step_fn: Function): Prediction;
    reconnect(): Promise<void>;
    sample(entity_id: number, field: string, time?: number | null): number | undefined;
    sendCommand(data: Uint8Array | number[]): number | undefined;
    sendEnum(data: Uint8Array | number[]): void;
    send(kind: string, data: any): void;
    tickPredictedEvents(): void;
    tickSpawns(dt_sec: number): void;
    readonly clockRoundTrip: number | undefined;
    readonly input: any;
    readonly msg: any;
    readonly reconnectionToken: string;
    readonly renderTime: number | undefined;
    readonly roomId: string;
    readonly serverTime: number | undefined;
    readonly sessionId: string;
    readonly stateTime: any;
    readonly state: RoomState;
}

export class RoomState {
    private constructor();
    free(): void;
    [Symbol.dispose](): void;
    entityIds(): Int32Array;
    entity(id: number): EntityView | undefined;
    onAdd(cb: Function, fire_existing?: boolean | null): void;
    onRemove(cb: Function): void;
    readonly entityCount: number;
}

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_client_free: (a: number, b: number) => void;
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
    readonly entityview_dump: (a: number, b: number) => void;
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
    readonly prediction_command: (a: number, b: number, c: number) => number;
    readonly prediction_view: (a: number, b: number, c: number) => any;
    readonly room_clockRoundTrip: (a: number, b: number) => void;
    readonly room_driftStatus: (a: number, b: number, c: number) => void;
    readonly room_input: (a: number) => any;
    readonly room_interpolate: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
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
    readonly room_ping: (a: number, b: any) => void;
    readonly room_predict: (a: number, b: number, c: number, d: number, e: any) => number;
    readonly room_predictWasm: (a: number, b: number, c: any, d: number) => any;
    readonly room_reconnect: (a: number) => any;
    readonly room_reconnectionToken: (a: number, b: number) => void;
    readonly room_renderTime: (a: number, b: number) => void;
    readonly room_roomId: (a: number, b: number) => void;
    readonly room_sample: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly room_send: (a: number, b: number, c: number, d: any) => void;
    readonly room_sendCommand: (a: number, b: number, c: number) => number;
    readonly room_sendEnum: (a: number, b: number, c: number) => void;
    readonly room_serverTime: (a: number, b: number) => void;
    readonly room_sessionId: (a: number, b: number) => void;
    readonly room_state: (a: number) => number;
    readonly room_stateTime: (a: number) => any;
    readonly room_tickPredictedEvents: (a: number) => void;
    readonly room_tickSpawns: (a: number, b: number) => void;
    readonly roomstate_entity: (a: number, b: number) => number;
    readonly roomstate_entityCount: (a: number) => number;
    readonly roomstate_entityIds: (a: number, b: number) => void;
    readonly roomstate_onAdd: (a: number, b: any, c: number) => void;
    readonly roomstate_onRemove: (a: number, b: any) => void;
    readonly cyg_client_interpolate: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_reckon_f32: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_render_time: (a: number, b: number) => number;
    readonly cyg_client_sample: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_set_interpolation: (a: number, b: number, c: number) => void;
    readonly cyg_client_set_interpolation_curve: (a: number, b: number) => void;
    readonly cyg_client_begin_resync: (a: number) => void;
    readonly cyg_client_feed_packet: (a: number, b: number, c: number) => void;
    readonly cyg_client_pending_events: (a: number) => number;
    readonly cyg_client_pop_event: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly cyg_client_take_changes: (a: number, b: number, c: number) => number;
    readonly cyg_client_track_changes: (a: number) => void;
    readonly cyg_client_interp_push: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly cyg_client_interp_sample: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_predict_input: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly cyg_client_reconcile: (a: number, b: number, c: number, d: number, e: number) => void;
    readonly cyg_client_step_visual: (a: number, b: number, c: number, d: number) => void;
    readonly cyg_client_matchmake_path: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_reconnect_room_id: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_rooms_path: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_seat_url: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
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
    readonly cyg_client_collection_ids: (a: number, b: number, c: number) => number;
    readonly cyg_client_command: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_command_ack: (a: number, b: number, c: number) => number;
    readonly cyg_client_dump_collection: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_dump_entity: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_encode_input: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => number;
    readonly cyg_client_encode_msg: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => number;
    readonly cyg_client_encode_ping: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_entity_ids: (a: number, b: number, c: number) => number;
    readonly cyg_client_get_bool: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_f32: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_i32: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_get_str: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_last_command: (a: number) => number;
    readonly cyg_client_link_ok: (a: number) => number;
    readonly cyg_client_pending_command: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_pending_command_count: (a: number) => number;
    readonly cyg_client_resend_commands: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_root: (a: number) => number;
    readonly cyg_client_schema_desc: (a: number, b: number, c: number) => number;
    readonly cyg_client_server_time: (a: number, b: number) => number;
    readonly cyg_client_set_command_redundancy: (a: number, b: number) => void;
    readonly cyg_client_set_time: (a: number, b: number) => void;
    readonly cyg_client_state_time: (a: number, b: number, c: number) => number;
    readonly cyg_client_tick_rate: (a: number) => number;
    readonly cyg_client_alloc: (a: number) => number;
    readonly cyg_client_correct_prediction: (a: number, b: number, c: number) => void;
    readonly cyg_client_dealloc: (a: number, b: number) => void;
    readonly cyg_client_drift_metrics: (a: number, b: number, c: number) => number;
    readonly cyg_client_drift_status: (a: number, b: number) => number;
    readonly cyg_client_event_confirm: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_confirm_channel: (a: number, b: number) => number;
    readonly cyg_client_event_has: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_predict: (a: number, b: number, c: bigint, d: number, e: number) => number;
    readonly cyg_client_event_reject: (a: number, b: number, c: bigint) => number;
    readonly cyg_client_event_tick: (a: number, b: number) => void;
    readonly cyg_client_free: (a: number) => void;
    readonly cyg_client_new: () => number;
    readonly cyg_client_predict: (a: number, b: number) => void;
    readonly cyg_client_predict_field: (a: number, b: number, c: number, d: number, e: number) => void;
    readonly cyg_client_predicted: (a: number, b: number, c: number) => number;
    readonly cyg_client_prediction_server: (a: number, b: number, c: number, d: number) => number;
    readonly cyg_client_prediction_view: (a: number, b: number, c: number, d: number, e: number) => number;
    readonly cyg_client_prediction_view_between: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly cyg_client_set_predicted: (a: number, b: number, c: number) => void;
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
    readonly cyg_client_stop_predicting: (a: number) => void;
    readonly __wasm_bindgen_func_elem_529: (a: number, b: number, c: any, d: any, e: any) => any;
    readonly __wasm_bindgen_func_elem_1448: (a: number, b: number, c: number, d: any) => void;
    readonly __wasm_bindgen_func_elem_1450: (a: number, b: number, c: any, d: any) => void;
    readonly __wasm_bindgen_func_elem_527: (a: number, b: number, c: any) => any;
    readonly __wasm_bindgen_func_elem_528: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_528_72: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_528_73: (a: number, b: number, c: any) => void;
    readonly __wasm_bindgen_func_elem_526: (a: number, b: number) => void;
    readonly __wbindgen_export: (a: number, b: number) => number;
    readonly __wbindgen_export2: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_export3: (a: number, b: number, c: number) => void;
    readonly __wbindgen_export4: (a: number) => void;
    readonly __wbindgen_export5: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_export6: (a: number, b: number) => void;
    readonly __wbindgen_add_to_stack_pointer: (a: number) => number;
    readonly __wbindgen_export7: (a: number, b: number) => void;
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
