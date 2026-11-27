// How long the web SDK needs to apply a state update, by state size. Works in Node
// and in a browser; no server needed.
import { Room } from "../cyg.js";

const TAG_STATE = 1;
const TAG_SCHEMA = 4;
const FIELDS = 4;

/** `[1][entity i32][field u8][kind f32][value]` */
function upsert(out, entity, field, value) {
  const bytes = new Uint8Array(11);
  const view = new DataView(bytes.buffer);
  bytes[0] = 1;
  view.setInt32(1, entity, true);
  bytes[5] = field;
  bytes[6] = 2;
  view.setFloat32(7, value, true);
  out.push(bytes);
}

function statePackets(operations) {
  const packets = [];
  for (let start = 0; start < operations.length; start += 2000) {
    const chunk = operations.slice(start, start + 2000);
    const packet = new Uint8Array(1 + chunk.reduce((n, op) => n + op.length, 0));
    packet[0] = TAG_STATE;
    let at = 1;
    for (const op of chunk) {
      packet.set(op, at);
      at += op.length;
    }
    packets.push(packet);
  }
  return packets;
}

function median(samples) {
  return samples.sort((a, b) => a - b)[samples.length >> 1];
}

async function measure(entities) {
  const room = await Room.create("bench", null);
  const schema = new TextEncoder().encode("0:2:x,1:2:y,2:2:hp,3:2:score");
  room.handlePacket(new Uint8Array([TAG_SCHEMA, ...schema]));

  const initial = [];
  for (let id = 1; id <= entities; id++) {
    for (let f = 0; f < FIELDS; f++) upsert(initial, id, f, f);
  }
  let started = performance.now();
  for (const packet of statePackets(initial)) room.handlePacket(packet);
  const load = performance.now() - started;

  let value = 0;
  const update = (moved) => {
    const samples = [];
    // Browser timers are coarse, so each sample times several updates. At least
    // 10 samples, but never more than about two seconds.
    const deadline = performance.now() + 2000;
    for (let i = 0; i < 40 && (i < 10 || performance.now() < deadline); i++) {
      const packets = [];
      for (let n = 0; n < 20; n++) {
        const operations = [];
        // A new value each time, so every update is a real change.
        value++;
        for (let id = 1; id <= moved; id++) upsert(operations, id, 0, value + id);
        packets.push(...statePackets(operations));
      }
      started = performance.now();
      for (const packet of packets) room.handlePacket(packet);
      samples.push((performance.now() - started) / 20);
    }
    return median(samples);
  };
  const result = {
    entities,
    loadMs: load,
    oneFieldMs: update(1),
    onePercentMs: update(Math.max(1, entities / 100)),
  };
  if (room.state.entities.size !== entities) throw new Error("state was not applied");
  room.leave();
  return result;
}

export async function runBenchmark(sizes = [100, 1000, 8000]) {
  const results = [];
  for (const entities of sizes) results.push(await measure(entities));
  return results;
}

export function formatBenchmark(results) {
  const row = (cells) => cells.map((c) => String(c).padStart(14)).join("");
  return [
    row(["entities", "first load ms", "1 field ms", "1% moved ms"]),
    ...results.map((r) =>
      row([r.entities, r.loadMs.toFixed(1), r.oneFieldMs.toFixed(3), r.onePercentMs.toFixed(3)])
    ),
  ].join("\n");
}

if (typeof process !== "undefined" && process.argv[1]?.endsWith("bench.mjs")) {
  console.log(formatBenchmark(await runBenchmark()));
}
