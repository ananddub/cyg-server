// Joining, reconnecting and leaving, with scripted sockets instead of a server:
//   node --test sdk/client/web/connection.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";

import { Client } from "./cyg.js";

const URL_OF_SEAT = "ws://example.test:3000/ws/arena";

/** The server's join confirmation for player `id`. */
const confirmation = (id) => new Uint8Array([7, id, 0, 0, 0]);

class FakeSocket {
  constructor(url) {
    this.url = url;
    this.sent = [];
    /** The code `close` was called with, once it was. */
    this.closedWith = undefined;
    this.readyState = 1;
  }

  send(bytes) {
    this.sent.push(new Uint8Array(bytes));
  }

  close(code) {
    this.closedWith = code ?? 1005;
    this.readyState = 3;
  }

  /** The server side or the network ends the connection. */
  end(code) {
    this.readyState = 3;
    this.onclose?.({ code });
  }

  receive(bytes) {
    this.onmessage?.({ data: bytes });
  }
}

const pause = (ms) => new Promise((r) => setTimeout(r, ms));

async function until(what, check) {
  for (let i = 0; i < 400; i++) {
    if (check()) return;
    await pause(5);
  }
  assert.fail(`timed out waiting for ${what}`);
}

function setup(reconnection) {
  const sockets = [];
  const client = new Client("ws://example.test:3000", undefined, {
    reconnection: { minDelayMs: 20, maxDelayMs: 40, maxRetries: 3, ...reconnection },
    createSocket: (url) => {
      const socket = new FakeSocket(url);
      sockets.push(socket);
      return socket;
    },
  });
  return { client, sockets };
}

async function joined(reconnection) {
  const { client, sockets } = setup(reconnection);
  const joining = client.reconnect(URL_OF_SEAT);
  await until("the socket", () => sockets.length === 1);
  sockets[0].receive(confirmation(7));
  const room = await joining;
  const log = [];
  room.onDrop((code) => log.push(`drop ${code}`));
  room.onReconnect(() => log.push("reconnect"));
  room.onLeave((code) => log.push(`leave ${code}`));
  return { room, sockets, log };
}

/** What the application sent: input frames, without the clock's pings. */
const sentMessages = (socket) => socket.sent.filter((frame) => frame[0] === 1);

/** The message name inside an encoded frame: `[header 8][tag][length u16][name]`. */
const sentName = (frame) =>
  new TextDecoder().decode(frame.subarray(11, 11 + frame[9] + frame[10] * 256));

test("a join resolves once the server confirms the seat", async () => {
  const { room, sockets } = await joined();
  assert.equal(room.sessionId, "7");
  assert.equal(room.roomId, "arena");
  assert.equal(room.reconnectionToken, URL_OF_SEAT);
  assert.equal(sockets[0].url, URL_OF_SEAT);
  room.leave();
});

test("a connection closed before the confirmation fails the join", async () => {
  const { client, sockets } = setup();
  const joining = client.reconnect(URL_OF_SEAT);
  await until("the socket", () => sockets.length === 1);
  sockets[0].end(1006);
  await assert.rejects(joining, /connection closed before joining \(1006\)/);
  await pause(60);
  assert.equal(sockets.length, 1, "a failed join is not retried");
});

test("a lost connection is resumed and held messages follow in order", async () => {
  const { room, sockets, log } = await joined();
  sockets[0].end(1006);
  assert.deepEqual(log, ["drop 1006"]);
  room.send("first", "a");
  room.send("second", "b");
  await until("a new socket", () => sockets.length === 2);
  assert.equal(sockets[1].url, URL_OF_SEAT);
  room.send("third", "c");
  assert.equal(sockets[1].sent.length, 0, "nothing is sent before the seat is confirmed");

  sockets[1].receive(confirmation(7));
  await until("reconnect", () => log.includes("reconnect"));
  assert.deepEqual(sentMessages(sockets[1]).map(sentName), ["first", "second", "third"]);
  room.send("fourth", "d");
  assert.equal(sentMessages(sockets[1]).length, 4);
  assert.deepEqual(log, ["drop 1006", "reconnect"]);
  room.leave();
});

test("an attempt that fails is followed by another", async () => {
  const { room, sockets, log } = await joined();
  sockets[0].end(1006);
  await until("first attempt", () => sockets.length === 2);
  sockets[1].end(1006);
  await until("second attempt", () => sockets.length === 3);
  sockets[2].receive(confirmation(7));
  await until("reconnect", () => log.includes("reconnect"));
  assert.deepEqual(log, ["drop 1006", "reconnect"]);
  room.leave();
});

test("reconnection gives up after the allowed attempts", async () => {
  const { sockets, log } = await joined({ maxRetries: 2 });
  sockets[0].end(1006);
  await until("first attempt", () => sockets.length === 2);
  sockets[1].end(1006);
  await until("second attempt", () => sockets.length === 3);
  sockets[2].end(1006);
  await until("giving up", () => log.includes("leave 4003"));
  await pause(80);
  assert.equal(sockets.length, 3);
  assert.deepEqual(log, ["drop 1006", "leave 4003"]);
});

for (const code of [1000, 4000, 4001]) {
  test(`close code ${code} ends the room without reconnecting`, async () => {
    const { sockets, log } = await joined();
    sockets[0].end(code);
    await pause(60);
    assert.equal(sockets.length, 1);
    assert.deepEqual(log, [`leave ${code}`]);
  });
}

test("with reconnection disabled a lost connection ends the room", async () => {
  const { sockets, log } = await joined({ enabled: false });
  sockets[0].end(1006);
  await pause(60);
  assert.equal(sockets.length, 1);
  assert.deepEqual(log, ["leave 1006"]);
});

test("leaving closes with the consented code and reports it", async () => {
  const { room, sockets, log } = await joined();
  room.leave();
  assert.equal(sockets[0].closedWith, 4000);
  sockets[0].end(4000);
  assert.deepEqual(log, ["leave 4000"]);
  room.leave(); // a second call does nothing
});

test("leaving while waiting to reconnect reports it and stops trying", async () => {
  const { room, sockets, log } = await joined();
  sockets[0].end(1006);
  room.leave();
  await pause(80);
  assert.equal(sockets.length, 1);
  assert.deepEqual(log, ["drop 1006", "leave 4000"]);
});

test("leaving during an attempt closes it and reports once", async () => {
  const { room, sockets, log } = await joined();
  sockets[0].end(1006);
  await until("an attempt", () => sockets.length === 2);
  room.leave();
  assert.notEqual(sockets[1].closedWith, undefined);
  sockets[1].end(1006);
  await pause(80);
  assert.equal(sockets.length, 2);
  assert.deepEqual(log, ["drop 1006", "leave 4000"]);
});

test("a room resumed after giving up reports a later leave", async () => {
  const { room, sockets, log } = await joined({ maxRetries: 0 });
  sockets[0].end(1006);
  assert.deepEqual(log, ["drop 1006", "leave 4003"]);
  const resumed = room.reconnect();
  sockets[1].receive(confirmation(7));
  await resumed;
  room.leave();
  sockets[1].end(4000);
  assert.deepEqual(log, ["drop 1006", "leave 4003", "reconnect", "leave 4000"]);
});

test("a listener that throws does not stop reconnection", async () => {
  const { room, sockets, log } = await joined();
  const off = room.onDrop(() => {
    throw new Error("listener failed");
  });
  assert.throws(() => sockets[0].end(1006), /listener failed/);
  off();
  await until("a new socket", () => sockets.length === 2);
  sockets[1].receive(confirmation(7));
  await until("reconnect", () => log.includes("reconnect"));
  room.leave();
});

test("the server's clock is followed while seated, and only then", async () => {
  const { room, sockets } = await joined({ minDelayMs: 150, maxDelayMs: 150 });
  const pings = (socket) => socket.sent.filter((frame) => frame[0] === 10);
  assert.equal(room.serverTime, undefined);
  await until("a few pings", () => pings(sockets[0]).length >= 3);

  // Answer one: the server's clock reads one hour.
  const ping = pings(sockets[0]).at(-1);
  const pong = new Uint8Array(9);
  pong.set([6, ...ping.subarray(8, 12)]);
  new DataView(pong.buffer).setUint32(5, 3_600_000, true);
  sockets[0].receive(pong);
  assert.ok(Math.abs(room.serverTime - 3_600_000) < 500, `${room.serverTime}`);
  assert.ok(room.clockRoundTrip >= 0);
  const before = room.serverTime;
  await pause(30);
  assert.ok(room.serverTime > before);

  sockets[0].end(1006);
  const sent = pings(sockets[0]).length;
  await pause(250);
  assert.equal(pings(sockets[0]).length, sent, "no pings on a lost connection");
  assert.equal(room.serverTime, undefined, "the next server may have another clock");
  room.leave();
});
