export function loadCygWasm(wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer): Promise<WebAssembly.Exports>;

export interface EntityView {
  readonly id: number;
  [field: string]: any;
  onChange(cb: (entity: EntityView) => void): () => void;
}

export interface EntityCollection extends Map<number, EntityView> {
  onAdd(cb: (entity: EntityView, id: number) => void, triggerExisting?: boolean): () => void;
  onRemove(cb: (entity: EntityView, id: number) => void): () => void;
}

export interface RoomState {
  readonly entities: EntityCollection;
  getF32(entityId: number, field: string): number | undefined;
  getI32(entityId: number, field: string): number | undefined;
  getStr(entityId: number, field: string): string | undefined;
}

export class Room {
  readonly name: string;
  readonly state: RoomState;
  static create(name: string, ws: WebSocket | null, wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer): Promise<Room>;
  onMessage(type: string, cb: (data: any, raw: Uint8Array) => void): () => void;
  onStateChange(cb: (state: RoomState) => void): () => void;
  onTimedState(cb: (serverMs: number, inputSeq: number, payload: Uint8Array) => void): () => void;
  onLeave(cb: (code: number) => void): void;
  send(type: string, data?: string | Uint8Array | Record<string, any>): void;
  sendInput(bytes: Uint8Array, reliable?: boolean, tick?: number): void;
  predictInput(seq: number, dx: number, dy: number, dz?: number, dt?: number): void;
  stepVisual(dt: number, decayRate?: number): [number, number, number];
  pushRemoteSnapshot(entityId: number, serverMs: number, x: number, y: number, z?: number): void;
  sampleRemote(entityId: number, renderMs: number): [number, number, number] | null;
  handlePacket(bytes: Uint8Array): void;
  reconnect(): Promise<Room>;
  leave(): void;
}

export function seatWsUrl(
  baseWsUrl: string,
  seat?: { wsPort?: number; wsPath?: string; seatToken?: string } | null
): string;

export class Client {
  constructor(url: string, wasmUrlOrBytes?: string | URL | Uint8Array | ArrayBuffer);
  joinOrCreate(roomName: string): Promise<Room>;
}
