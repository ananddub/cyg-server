export function encodeFrame(
  opcode: number,
  flags: number,
  seq: number,
  tick: number,
  payload?: Uint8Array
): Uint8Array;

export function encodeMessagePayload(
  type: string,
  data?: string | Uint8Array
): Uint8Array;

export interface RoomState {
  entities: Map<number, Record<string, number | boolean>>;
}

export class Room {
  readonly name: string;
  readonly state: RoomState;
  onMessage(type: string, cb: (payload: Uint8Array) => void): () => void;
  onStateChange(cb: (state: RoomState) => void): () => void;
  onTimedState(
    cb: (serverMs: number, inputSeq: number, payload: Uint8Array) => void
  ): () => void;
  onLeave(cb: (code: number) => void): void;
  send(type: string, data?: string | Uint8Array): void;
  sendInput(bytes: Uint8Array, reliable?: boolean, tick?: number): void;
  leave(): void;
  handlePacket(bytes: Uint8Array): void;
}

export class Client {
  constructor(url: string);
  joinOrCreate(roomName: string): Promise<Room>;
}
