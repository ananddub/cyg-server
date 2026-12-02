# @cyg/client

The CYG browser / Node client: the `cyg-web` wasm netcode (join, state sync, interpolation, prediction with
reconciliation, typed input) plus the display smoothing every predicted entity wants.

```ts
import init, { Client } from "@cyg/client";
import { PoseSmoother } from "@cyg/client/smooth";
```

| export | what |
|---|---|
| `@cyg/client` | `pkg/cyg_web.js` (wasm-bindgen `Client`, `Room`, `Prediction`…) with `pkg/cyg_web.d.ts` |
| `@cyg/client/smooth` | `PoseSmoother<F>` (generic over the channel names: with `F = NumKeys<Entity>` a typo like `display("yaww")` does not compile), `NumKeys<E>`, `FOLLOW_MS`, `OFFSET_MS`, `wrapPi`: the critically-damped follower (short-way angles, never under the floor channel, teleport / frame-change snaps, eased server correction, `smooth: false`; `pose(state, out)` reads the whole drawn pose into a reused object in one call) |
| `@cyg/client/cyg_web_bg.wasm` | the wasm binary, for bundlers / Node that load it explicitly (`init({ module_or_path })`) |

`room.schemaHashes` (`{ msg?, server?, input? }`, FNV-1a 64 hex of the schema JSON the server announced) is what a generated `cyg.gen.ts` compares with its `SCHEMA_HASHES` on join ("Schema mismatch — run cyg build"); the generated `TownRoom` wraps the raw `Room` (see `crates/cyg/README.md`), game code does not touch it.

`room.predictWasm(entityId, "game.predict.wasm", { world })` needs no field list when the Rust state derives `PredictState`:
the module exports its field names and its `#[predict(angle)]` facings, and `Prediction.fields` lists them.

```sh
npm run build   # cargo build -p cyg-web (wasm32) + wasm-bindgen -> pkg/
npm test        # PoseSmoother + codec unit tests
npm install     # dev only: TypeScript, which the `cyg.d.ts` type test runs from node_modules/.bin/tsc (or a tsc on PATH)
node --test --test-force-exit *.test.mjs   # every JS test; the E2E ones need `cargo build -p cyg-server` first
```

The `view_entity` E2E test (`view_entity_e2e.test.mjs`) reads the secret entity by its wire id `ENTITY_SPAN + 9001`: the guest's `secrets` map is its second `#[sync]` map, and `StateView::show/hide` and the client both use wire ids (`MapTracker::wire_id`), not map keys.

## Transport and join time

`transport: "auto"` (the default) tries WebRTC data channels first and falls back to the game WebSocket. A host with no usable network interface (loopback only) gathers no ICE candidate, so WebRTC can never open there: the client gives up after 500 ms without a local candidate (`CANDIDATE_WAIT_MS` in `crates/cyg-web/src/link.rs`) instead of waiting out the 4 s data-channel timeout, so a join takes about 0.6 s there (it took 4.1 s). Other WebRTC failures (a blocked UDP path, no answer) still fall back after the 4 s timeout.

## Page lifecycle (`pagehide` / `pageshow`)

* Tab closed or navigated away, and any page on the WebRTC transport (browsers never restore it from the back/forward cache, though Chrome still reports `persisted`): `room.leave()` is sent, the seat is freed at once (about 0.2 s measured; it used to be held for the server's 30 s idle timeout).
* Back/forward cache over the WebSocket (`persisted`): the link is closed as a drop, with no event handler left to run in the cached page (a handler run there would evict it). The server then applies the room's policy: with `allowReconnection(n)` in `onDrop` the seat is kept for `n` seconds, without it the seat is freed at once.
* `pageshow` with `persisted`: the room reconnects right away. Inside the window it resumes the same seat (`onDrop(1006)`, `onReconnect()`); after it the attempt fails and `onLeave(4003)` follows the retries (5 attempts, about 15 s), so the game can join again.

## 64-bit integers

`i64` / `u64` values (state fields, message and input fields, server events) are `bigint`, not `number`: `entity.get("id")`, `room.listen`, `onChange` and decoded messages return `bigint`s that are exact beyond 2^53, and a message or input field of that type takes a `bigint` (a plain number also works, exact up to 2^53). `room.setEventSchema(json)` (the generated client calls it with `SERVER_SCHEMA`) tells cyg-web which fields of a JSON server event are 64-bit.
