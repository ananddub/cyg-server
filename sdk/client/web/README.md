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
| `@cyg/client/smooth` | `PoseSmoother`, `FOLLOW_MS`, `OFFSET_MS`, `wrapPi`: the critically-damped follower (short-way angles, never under the floor channel, teleport / frame-change snaps, eased server correction, `smooth: false`) |
| `@cyg/client/cyg_web_bg.wasm` | the wasm binary, for bundlers / Node that load it explicitly (`init({ module_or_path })`) |

`room.predictWasm(entityId, "game.predict.wasm", { world })` needs no field list when the Rust state derives `PredictState`:
the module exports its field names and its `#[predict(angle)]` facings, and `Prediction.fields` lists them.

```sh
npm run build   # cargo build -p cyg-web (wasm32) + wasm-bindgen -> pkg/
npm test        # PoseSmoother + codec unit tests
```
