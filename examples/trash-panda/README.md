# Trash Panda Royale on cyg-server (Phases 0-2)

A Rust port of the deterministic shared simulation of [trash-panda-royale](https://github.com/) with **no Colyseus**.

| path | what |
|---|---|
| `sim/` (`trash-panda-sim`) | pure rlib: constants, `mulberry32`, geometry, baked town + collision/ray queries, lanes, districts, sewer, trains, fumes zone, hitscan, outfits, `sim::step_player`, and `predict` (`PredictState`/`PredictInput`/`PredictWorld`/`CygInput` glue) |
| `predict/` (`trash-panda-predict`) | `cdylib` for `wasm32-unknown-unknown`: `#[predict_step]` over `predict::{Raccoon, Cmd, World}` → `trash_panda_predict.wasm`, loaded by the browser's `room.predictWasm` (see `client/`) |
| `room/` (`trash-panda-room`) | `wasm32-unknown-unknown` guest: the whole `town` server (see below) |
| `cyg.toml` | `[rooms.town]` 16 players @ 30 Hz, `rewind` on |
| `tools/gen-city/` | bun scripts that bake `sim/data/city.json` and the golden vectors from the original TypeScript |

## The room (Phase 2)

A port of `src/server/*` with no Colyseus: `GameRoom` (`TownRoom`) + `AutoSync` over typed `StateSync` entities.

| module | what |
|---|---|
| `state`, `ids` | synced entities in one flat id space (a block of 65 536 ids per kind): `players`, `cars`, `npcs`, `grenades` are `#[sync(view_entity)]` (whole-entity secret), the roster, round/zone, loot, lids, posts, manholes and Garbage Day go to everyone |
| `interest` | the 64 m / 80 m `StateView` per client (spectators follow their target); a raccoon in a trash can or down the sewer is dropped from every other view once the dive has been seen (`BIN_REVEAL_MS`), and comes back the moment it surfaces |
| `msg` | `ServerMsg` (24 server→client messages, with `Vec` lists) and `ClientMsg` (`honk`, `taunt`, `spectate`, `gull`, and `dbg_*` behind the `dev` feature) |
| `round` | warmup → countdown → live → victory, fumes (`zone_at`), placements, wins, kills, kill credit |
| `combat` | hitscan / paw slap / blast with lag compensation (`rewind_record_pose` every tick, `rewind_at_rtt` per shooter), damage, run-overs, car-vs-car and trains |
| `traffic`, `peds`, `bins`, `sewers`, `poles`, `loot`, `gulls`, `garbage` | the AI cars, townsfolk, trash cans, manholes, lamp posts, loose loot, seagulls and Garbage Day |
| `game` | the room state, the 30 Hz step, input buffering (64 frames, sanitized, ≤ 4 stepped per tick), `allow_reconnection(20)` |
| `host` | the room's window on the host; `MockHost` records and scripts it so the whole room runs natively in tests |

```sh
cargo test -p trash-panda-sim                     # parity + fuzz + dhat zero-alloc
cargo build -p trash-panda-room --target wasm32-unknown-unknown --release
cargo test -p trash-panda-room                    # unit/property tests on MockHost + the wasm built and run in the Wasmtime host
cargo test -p trash-panda-room --features dev     # also routes the dbg_* messages

# regenerate the baked town and the golden vectors from the TS original
S=/path/to/trash-panda-royale/src/shared
bun tools/gen-city/gen-city.ts   $S sim/data
bun tools/gen-city/gen-golden.ts $S sim/data
```

`city.json` also carries the sidewalk graph (`nav`) that townsfolk walk and spawn points are picked from.

The town (`generateV2()`, no seed) is baked from the TypeScript generator rather than re-implemented:
every box, ramp, pit, bin, pole and street the step reads is bit-identical. Traffic lanes and the sewer
are rebuilt in Rust from the baked street graph and are checked against the TS ones.

## Build, test, verify (Phase 5)

Requires Rust (with the `wasm32-unknown-unknown` target), Node >= 22 and npm.

```sh
# everything in one go: wasm guests, cyg-server, sim/room tests, client tsc + vite build, E2E, 16-bot load
examples/trash-panda/scripts/verify.sh

# or step by step (from the repo root)
cargo build -p trash-panda-room -p trash-panda-predict --target wasm32-unknown-unknown --release
cargo build -p cyg-server
cd examples/trash-panda/client
npm ci
npm run build:predict                                                     # trash_panda_predict.wasm -> public/
npm run build                                                             # tsc --noEmit + vite build
npm test                                                                  # real-server E2E + step events
node --import ./test/ts-register.mjs --test --test-force-exit test/load.test.mjs   # 16 bots @ 30 Hz, ~12 s (SOAK_MS=…)
```

`test/load.test.mjs` starts the real `target/debug/cyg-server` with `trash_panda_room.wasm`, joins 16 `cyg-web` bots,
drives movement/fire/use/jump/grenades at 30 Hz through warmup → countdown → live, and asserts: one room with 16 seats,
no panics/traps in the server log, the server still ready, driver rate ≥ 24 Hz, RTT p99 < 250 ms, full rosters and acks
advancing on every client, and no dropped connections.

## License / attribution

MIT. The game design, art and simulation are ported from
[trash-panda-royale](https://github.com/) (MIT licensed); see `client/LICENSE` for the copyright notice, which must be
kept in copies and derivatives.
