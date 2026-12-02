# Trash Panda Royale on cyg-server (Phases 0-2)

A Rust port of the deterministic shared simulation of [trash-panda-royale](https://github.com/) with **no Colyseus**.

One crate (`trash-panda`, `crate-type = ["cdylib", "rlib"]`), one `cyg.toml`, one `game.wasm`.

| path | what |
|---|---|
| `src/sim/` | the pure deterministic simulation shared by server and browser: constants, `mulberry32`, geometry, baked town + collision/ray queries, lanes, districts, sewer, trains, fumes zone, hitscan, outfits, `sim::step::step_player` over `PlayerMotion`, and `sim::predict` (`PredictInput`/`PredictWorld`/`CygInput` glue; `PlayerMotion` itself is the `#[derive(PredictState)]` state, f64 / int / bool fields riding f32 slots, `yaw` / `lyaw` marked `#[predict(angle)]`: there is no parallel 27-field mirror; the world carries cars, townsfolk, loot and the dynamic bin / pole / manhole facts, and `cyg_predict_events_*` reports the lamp posts a step knocked over and the people it ran over) |
| `src/state/` | the synced entities (`state`), the wire id space (`state::ids`: one block of ids per kind, the flat-id space the generated `cyg.gen.ts` mirrors) and the server-side runtime model (`state::model`: `Player { motion: PlayerMotion, .. }`, cars, townsfolk) |
| `src/room.rs`, `src/room/` | the `town` room: one `#[cyg::room]` impl with `#[on_create]`, `#[on_join]`, `#[on_message]`, `#[on_step]`, `#[on_tick]`, `#[on_leave]`..., and the systems (see below) |
| `src/lib.rs` | crate root (`cdylib` + `rlib`); the browser prediction half is the room's `#[predict(events = ...)]` step in `src/room.rs` (`fn predict_player(&mut PlayerMotion, &Cmd, &World)`, plus the `cyg_predict_events_*` exports, with no raw `extern "C"` in the crate), the same `step_player` in the browser |
| `cyg.toml` | `[rooms.town]` 16 players @ 30 Hz, `rewind` on, `[client] slice = true`, and `[cli] ts_*`: which Rust types `cyg build` turns into the typed client `client/src/net/cyg.gen.ts` |
| `tools/gen-city/` | bun scripts that bake `src/sim/data/city.json` and the golden vectors from the original TypeScript |

`cyg build --dir examples/trash-panda` builds `game.wasm` (the room) and tree-shakes its `cyg_predict_*` half into
`game.predict.wasm` for the browser (it verifies the predict half reaches no host import). It also regenerates
`client/src/net/cyg.gen.ts` from the compiled schemas (`PlayerSt`… field tables, the id blocks, `ServerMsg` +
`room.onMessage("Shot", …)`, `room.input.Frame(…)`, `room.msg.Honk()`, `TownOptions`, `SCHEMA_HASH`, `connectTownRoom(url, { options })`): add a
`ServerMsg` variant or a synced field in Rust and the client's types change with it, with nothing to mirror by hand.

## The room (Phase 2)

A port of `src/server/*` with no Colyseus: `GameRoom` (`TownRoom`) + `AutoSync` over typed `StateSync` entities.

| module | what |
|---|---|
| `state`, `state::ids` | synced entities in one flat id space (a block of 65 536 ids per kind): `players`, `cars`, `npcs`, `grenades` are `#[sync(view_entity)]` (whole-entity secret; `NpcSt` uses the struct-level `#[sync(default = "unreliable")]`, so only its two reliable fields are marked `#[sync(reliable)]`), the roster, round/zone, loot, lids, posts, manholes and Garbage Day go to everyone |
| `interest` | the 64 m / 80 m `StateView` per client (spectators follow their target); a raccoon in a trash can or down the sewer is dropped from every other view once the dive has been seen (`BIN_REVEAL_MS`), and comes back the moment it surfaces |
| `msg` | `ServerMsg` (24 server→client messages, with `Vec` lists) and `ClientMsg` (`honk`, `taunt`, `spectate`, `gull`, and `dbg_*` behind the `dev` feature), both `#[derive(CygMessage)]` enums on the wire as `[variant_u8][fields_LE]` |
| `round` | warmup → countdown → live → victory, fumes (`zone_at`), placements, wins, kills, kill credit |
| `combat` | hitscan / paw slap / blast with lag compensation (`rewind_record_pose` every tick, `rewind_at_rtt` per shooter), damage, run-overs, car-vs-car and trains |
| `traffic`, `peds`, `bins`, `sewers`, `poles`, `loot`, `gulls`, `garbage` | the AI cars, townsfolk, trash cans, manholes, lamp posts, loose loot, seagulls and Garbage Day |
| `game` | the room state, the 30 Hz step, input buffering (64 frames, sanitized, ≤ 4 stepped per tick), `allow_reconnection(20)` |
| `host` | the room's window on the host; `MockHost` records and scripts it so the whole room runs natively in tests |

### Typed wire syntax

No hand-written byte slicing: every message and input frame is a derived enum.

```rust
// src/room/msg.rs: typed, byte-synced messages
#[derive(CygMessage, Debug, Clone, PartialEq)]
pub enum ClientMsg { Honk, Spectate { target: i32 }, Gull { on: bool }, Taunt }

// src/sim/predict.rs: one input frame, shared by room and browser prediction
#[derive(PredictInput, engine_sdk::CygInput)]
pub enum Cmd { Frame { mx: i8, mz: i8, throttle: i8, steer: i8, aim: f32, pitch: i16, buttons: u8, weapon: u8 } }

// src/room.rs: typed handlers on one inherent impl
// input / msg / options are inferred from the handler signatures below; `server_msg` is announced lazily
// on the first `send`/`broadcast_bin` (all of them remain optional explicit overrides).
#[cyg::room(max_clients = 16)]
impl TownRoom {
    #[on_message] fn on_message(&mut self, client: Client, msg: ClientMsg) { /* match msg */ }
    #[on_step]    fn step_input(&mut self, client: Client, number: u32, cmd: &Cmd) { /* queue the typed frame */ }
    #[on_tick]    fn tick(&mut self) { self.step(1.0 / TICK_RATE); }
}
```

`#[on_step]` receives each frame already decoded: `#[cyg::room(input = Cmd)]` runs `Cmd::decode_input` (`CygInput`) before
calling it, so the room never touches raw bytes (no `decode_frame`, no `#[on_command]`). `number` is already resolved by the SDK (a frame without a command number continues the client's own count, cleared on leave/drop), and `&RoomContext`, `tick`, `dt` are dropped from the hooks that don't use them (`number` stays required).

```sh
cargo run -p cyg -- build --dir examples/trash-panda --no-client   # game.wasm + game.predict.wasm
cargo test -p trash-panda                         # sim parity + fuzz + dhat zero-alloc, room tests on MockHost, the wasm run in the Wasmtime host
cargo test -p trash-panda --features dev          # also routes the dbg_* messages

# regenerate the baked town and the golden vectors from the TS original
S=/path/to/trash-panda-royale/src/shared
bun tools/gen-city/gen-city.ts   $S src/sim/data
bun tools/gen-city/gen-golden.ts $S src/sim/data
```

`city.json` also carries the sidewalk graph (`nav`) that townsfolk walk and spawn points are picked from.

The town (`generateV2()`, no seed) is baked from the TypeScript generator rather than re-implemented:
every box, ramp, pit, bin, pole and street the step reads is bit-identical. Traffic lanes and the sewer
are rebuilt in Rust from the baked street graph and are checked against the TS ones.

Train poses follow a timetable on the server's monotonic clock. The room and client
prediction evaluate collisions at a smoothed stamp for each input. The room derives
it from input arrival time and the client estimates arrival from server time plus
half a round trip. Both advance the stamp at the input cadence, adjust it gradually
toward the measured time, and resync after a large gap.

## Build, test, verify (Phase 5)

Requires Rust (with the `wasm32-unknown-unknown` target), Node >= 22 and npm.

```sh
# everything in one go: wasm guests, cyg-server, sim/room tests, client tsc + vite build, E2E, 16-bot load
examples/trash-panda/scripts/verify.sh

# or step by step (from the repo root)
cargo build -p cyg -p cyg-server
cd examples/trash-panda/client
npm ci
npm run build:wasm                                                        # cyg build -> game.predict.wasm in public/
npm run build                                                             # tsc --noEmit + vite build
npm test                                                                  # real-server E2E + step events
node --import ./test/ts-register.mjs --test --test-force-exit test/load.test.mjs   # 16 bots @ 30 Hz, ~12 s (SOAK_MS=…)
```

`test/load.test.mjs` starts the real `target/debug/cyg-server` with `game.wasm`, joins 16 `cyg-web` bots,
drives movement/fire/use/jump/grenades at 30 Hz through warmup → countdown → live, and asserts: one room with 16 seats,
no panics/traps in the server log, the server still ready, driver rate ≥ 24 Hz, RTT p99 < 250 ms, full rosters and acks
advancing on every client, and no dropped connections.

## License / attribution

Apache-2.0 (server and SDK integration). The game design, art and simulation are ported from
[trash-panda-royale](https://github.com/) (MIT licensed); see `client/LICENSE` for the copyright notice, which must be
kept in copies and derivatives.
