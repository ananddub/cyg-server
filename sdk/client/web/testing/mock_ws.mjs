// A scripted WebSocket game server for SDK tests: the test decides every byte the
// client receives. No dependencies (RFC 6455 binary frames by hand).
import { createHash } from "node:crypto";
import { createServer } from "node:http";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/** A server->client binary frame (unmasked). */
function frame(payload) {
  const len = payload.length;
  const head =
    len < 126
      ? Buffer.from([0x82, len])
      : len < 65536
        ? Buffer.from([0x82, 126, len >> 8, len & 255])
        : (() => {
            const b = Buffer.alloc(10);
            b[0] = 0x82;
            b[1] = 127;
            b.writeBigUInt64BE(BigInt(len), 2);
            return b;
          })();
  return Buffer.concat([head, Buffer.from(payload)]);
}

/** Client frames (masked) in `buf`, as `{ opcode, payload }`; the rest stays buffered. */
function parseFrames(state) {
  const out = [];
  for (;;) {
    const b = state.buf;
    if (b.length < 2) break;
    let len = b[1] & 0x7f;
    let off = 2;
    if (len === 126) {
      if (b.length < 4) break;
      len = b.readUInt16BE(2);
      off = 4;
    } else if (len === 127) {
      if (b.length < 10) break;
      len = Number(b.readBigUInt64BE(2));
      off = 10;
    }
    const masked = (b[1] & 0x80) !== 0;
    const need = off + (masked ? 4 : 0) + len;
    if (b.length < need) break;
    const mask = masked ? b.subarray(off, off + 4) : null;
    const data = Buffer.from(b.subarray(off + (masked ? 4 : 0), need));
    if (mask) for (let i = 0; i < data.length; i++) data[i] ^= mask[i & 3];
    out.push({ opcode: b[0] & 0x0f, payload: new Uint8Array(data) });
    state.buf = b.subarray(need);
  }
  return out;
}

/**
 * Listens on a free port. `server.seat` is a reservation for `Client.consumeSeatReservation`.
 * Each connection gets `JOINED` (player id `playerId`) and is handed to `onConnect(conn)`.
 */
export async function mockServer({ playerId = 1, onConnect } = {}) {
  const connections = [];
  const http = createServer((_req, res) => res.writeHead(404).end());
  http.on("upgrade", (req, socket) => {
    const key = req.headers["sec-websocket-key"];
    const accept = createHash("sha1").update(key + GUID).digest("base64");
    socket.write(
      `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    const state = { buf: Buffer.alloc(0) };
    const conn = {
      url: req.url,
      /** Binary frames the client sent, in order. */
      received: [],
      closed: false,
      send: (bytes) => socket.write(frame(bytes)),
      close: () => socket.end(),
    };
    socket.on("data", (chunk) => {
      state.buf = Buffer.concat([state.buf, chunk]);
      for (const f of parseFrames(state)) {
        if (f.opcode === 2) conn.received.push(f.payload);
        else if (f.opcode === 8) socket.end();
      }
    });
    socket.on("close", () => (conn.closed = true));
    socket.on("error", () => {});
    connections.push(conn);
    conn.send(new Uint8Array([7, playerId & 255, (playerId >> 8) & 255, 0, 0]));
    onConnect?.(conn);
  });
  await new Promise((r) => http.listen(0, "127.0.0.1", r));
  const port = http.address().port;
  return {
    port,
    base: `http://127.0.0.1:${port}`,
    seat: { roomId: "mock", wsPort: port, wsPath: "/ws/mock", seatToken: "t" },
    connections,
    /** The newest connection. */
    get conn() {
      return connections.at(-1);
    },
    close: () =>
      new Promise((r) => {
        for (const c of connections) c.close();
        http.closeAllConnections?.();
        http.close(() => r());
      }),
  };
}

const u32 = (n) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, (n >>> 24) & 255];
const f32b = (n) => [...new Uint8Array(new Float32Array([n]).buffer)];
const f64b = (n) => [...new Uint8Array(new Float64Array([n]).buffer)];
const str = (s) => {
  const b = new TextEncoder().encode(s);
  return [b.length & 255, b.length >> 8, ...b];
};

/** Builders for the server's wire format (see `engine-webrtc-protocol`). */
export const wire = {
  u32,
  f32b,
  schema: (desc) => new Uint8Array([4, ...new TextEncoder().encode(desc)]),
  ack: (number, tick = 1) => new Uint8Array([8, ...u32(number), ...u32(tick)]),
  message: (kind, payload = []) => {
    const k = new TextEncoder().encode(kind);
    return new Uint8Array([2, k.length & 255, k.length >> 8, ...k, ...payload]);
  },
  pong: (nonce, ms) => new Uint8Array([6, ...u32(nonce), ...u32(ms)]),
  /** `[STATE]` + ops (arrays of bytes) + optional `OP_TIME`. */
  state: (ops, stamp) =>
    new Uint8Array([1, ...ops.flat(), ...(stamp ? [11, ...u32(stamp.tick), ...u32(stamp.ms)] : [])]),
  f32: (entity, field, v) => [1, ...u32(entity), field, 2, ...f32b(v)],
  i32: (entity, field, v) => [1, ...u32(entity), field, 1, ...u32(v)],
  f64: (entity, field, v) => [1, ...u32(entity), field, 8, ...f64b(v)],
  ref: (entity, field, id) => [1, ...u32(entity), field, 5, ...u32(id)],
  mapNew: (id) => [10, ...u32(id)],
  mapSet: (id, key, valueBytes) => [3, ...u32(id), ...str(key), ...valueBytes],
  arrayLen: (id, len) => [6, ...u32(id), ...u32(len)],
  arraySet: (id, index, valueBytes) => [5, ...u32(id), ...u32(index), ...valueBytes],
  valF32: (v) => [2, ...f32b(v)],
  valRef: (id) => [5, ...u32(id)],
  valStr: (s) => [4, ...str(s)],
};
