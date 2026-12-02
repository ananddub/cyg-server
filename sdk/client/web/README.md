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
```

## Transport and join time

`transport: "auto"` (the default) tries WebRTC data channels first and falls back to the game WebSocket. A host with no usable network interface (loopback only) gathers no ICE candidate, so WebRTC can never open there: the client gives up after 500 ms without a local candidate (`CANDIDATE_WAIT_MS` in `crates/cyg-web/src/link.rs`) instead of waiting out the 4 s data-channel timeout, so a join takes about 0.6 s there (it took 4.1 s). Other WebRTC failures (a blocked UDP path, no answer) still fall back after the 4 s timeout.
