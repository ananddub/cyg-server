# Trash Panda Royale: the browser client on cyg-server

The PixiJS 3D client of [trash-panda-royale](https://github.com/pixijs/open-games/tree/main/trash-panda-royale)
(© Endel Dreyer, MIT: see `LICENSE`), with its netcode rebuilt on **cyg-web** (the wasm-bindgen client of
cyg-server). Rendering, views, HUD, audio and controls are the original's; **no Colyseus** package is used.

```sh
# terminal 1: the game server (builds game.wasm, runs cyg-server on http://localhost:3000, regenerates the typed client on save)
cyg dev

# terminal 2: the browser client on http://localhost:5173
cd examples/trash-panda/client
npm install                         # (bun install works too)
npm run dev                         # proxies /matchmake and /ws to cyg dev's web_port (3000); no env var needed
npm run build:wasm                  # cyg build: rebuild public/game.predict.wasm from the single game crate
npm run build                       # tsc --noEmit + vite build → dist/
npm test                            # real-server E2E (below)
```

`cyg dev` is run from `examples/trash-panda` (or pass `--dir`). `npm run dev` reads `web_port` from `../cyg.toml`
(default 3000); set `VITE_SERVER_URL=http://host:port` only to point the client at a different server.

## Layout

| path | what |
|---|---|
| `src/net/cyg.gen.ts` | **generated** by `cyg build` / `cyg dev` from the Rust schemas (`[cli] ts_*` in `../cyg.toml`), never edited: entity-id blocks (`kindOf`, `eidOf`, `ROUND_ID`…), one interface + wire→client field table per synced entity (`PlayerSt`, `FIELDS`, `WIRE_NAME`), the typed `ServerMsg` union (`ServerMsgOf<"Shot">`), `Cmd` / `InputApi` (`room.input.Frame(…)`), `ClientMsgApi` (`room.msg.Honk()`…) `EntityTypes` / `EntityOf<K>` / `FieldOf<K>` / `NumKeys<E>` / `GameState<E>` / `StateHooks<E>` (typed `onAdd` / `onChange` / `onRemove` / `listen`), `TownOptions` (from `#[derive(CygOptions)]`), `SCHEMA_HASH` + `SchemaMismatchError` (join fails with "Schema mismatch — run cyg build" when this file is stale), and `TownRoom` / `connectTownRoom(url, { options })` with `room.onMessage(tag, handler)`; the raw cyg-web room is private to `TownRoom` (`rawRoom()` is for `CygNet.ts` only) |
| `src/net/CygNet.ts` | `NetRoom` over the generated `TownRoom` (`cb` is `StateHooks<GameEntities>`, `sampleAt` / `Predict.value` / `Reconciler.display` take only the entity's numeric fields: `"yaww"` fails `tsc`; `src/net/typeSafety.ts` pins that with `@ts-expect-error`): the flat entity-id blocks → `GameState`, the server clock (`room.serverTime`/`renderTime`), `room.interpolate()` rules + `sample()`/`reckon()`, 30 Hz `Cmd::Frame` commands (`onCommandAck`), typed `onMessage("Shot", m => …)` / `msg.Honk()`, drop / reconnect |
| `src/net/Predict.ts` | what the Colyseus `Predict` gave the game, over cyg-web: `value()`/`pose()`/`readAt()` (`pose` reads a whole pose into a reused object in one call), the reconciler (the Rust step in WASM through `room.predictWasm`, replayed over unacked commands, each in the world it was issued in), predicted events, predicted spawns |
| `src/net/PredictWasm.ts` | `game.predict.wasm` glue: the frozen `World` snapshot (`encodeWorld`) and `RaccoonStepper` (the same exports run by hand, for remote bodies and tests; `pack` / `unpack` map a player by the module's own field list). The 27 field names and the angle fields are no longer listed in TypeScript: the wasm exports them (`cyg_fields`, `cyg_angles`) and `room.predictWasm` reads them |
| `src/net/stepEvents.ts` | the old step's event bits (`EV_JUMP`, `EV_FIRE`, a loot can grabbed, a stink bomb thrown…) read off `prev → next` of the predicted fields, for the game's immediate feedback |
| `src/net/wire.ts` | what the schemas cannot say, on top of `cyg.gen.ts`: how a few wire ints read in `GameState` (`CONV`: ids, the car driver, u32 outfits), the round's zone split, the `ROUND_EVENTS` / `HOLE_EVENTS` names, `Cmd::Frame` stick/button encoding (`frameArgs`). The id blocks, field tables and message types are no longer written by hand |
| `src/client/Game.ts` | the `Game` class: construction, `connect`, the frame loop, input, camera, spectating. Its state is plain (non-`private`) fields so the modules below can take the game as their first argument |
| `src/client/gameTypes.ts` | the entries (`CarEntry`, `PlayerEntry`, `NpcEntry`…), tunables and pure helpers (`pathAt`, `stepThrown`, `causeIcon`…) `Game` and its modules share |
| `src/client/worldSnapshot.ts` | the frozen `World` a predicted command reads. Allocation-free after warm-up: pooled entries, reused lists and `Set`, a `Float32Array` distance cache for the nearest-first car sort (the result is valid until the next call) |
| `src/client/{cars,players,npcs,grenades,worldViews}.ts` | per-frame drawing and poses: cars + skid marks, players / the gull / labels / state drawing, townsfolk and their flights, stink bombs, the static-ish world (sewer, garbage, pickups, poles, bushes, bins) |
| `src/client/aim.ts` | the crosshair ray, aim assist, local shots and punches |
| `src/client/netHandlers.ts` | `bindState` / `bindMessages`: the synced state and the server's messages wired to the game |
| `src/client/hudUpdate.ts` | the per-frame HUD update |
| `src/client/*` (the rest) | views, audio, camera, controls, HUD |
| `src/shared/*` | what the views still read: `kinematics.ts` (event bits, stink-bomb / dropping / wheel / lamp-post helpers — **not** the player step, which is Rust now), `map.ts` loads the baked town `city.json`; `train.ts` / `zone.ts` stay pure time/data TS; `schema.ts` is plain types |
| `public/game.predict.wasm` | the built prediction module (`npm run build:wasm`) |
| `test/collision.bench.mjs` | walks / drives a predicted raccoon into walls, bins, poles, ramps, moving cars and townsfolk on a real dev-build `cyg-server` and prints corrections, correction size and the largest on-screen pop per contact (`LEGACY_PHYS=1`: the build before the collision fixes; run with `node --import ./test/ts-register.mjs test/collision.bench.mjs`) |
| `test/e2e.test.mjs` | two cyg-web clients against a real `cyg-server` + the room wasm |

## How the netcode maps

* **Entities.** The room gives each kind a block of 65 536 ids (players are the client id itself). `NetRoom` routes by
  block into `state.players/cars/npcs/grenades/pickups/bins/poles/manholes/roster` and the singletons `round` / `garbage`
  (zone is flattened on the wire: `zx0…zstage`). `players`, `cars`, `npcs`, `grenades` are whole-entity secret: a raccoon
  in a trash can or the sewer simply isn't in anyone else's state (`EntityView` gone, `onRemove` fires).
* **Remote entities** are drawn `INTERP_DELAY_MS` (100) + rtt/2 behind the server clock: `room.interpolate()` rules (angles
  as radians, teleport `snap`) and `room.sample()`; NPCs and anything past the newest sample use `room.reckon()`.
* **Smoothing.** Remote players / cars are eased 30 / 25 ms (`SMOOTH_MS` in `CygNet.ts`, the original's `smoothMs`) on top of the interpolation to absorb 30 Hz patch jitter; teleports (`snap`) jump. `Game.frame` fixes ONE render time per frame (`Predict.setFrameTime`) that every pose read samples. The springs are display-only: the world the step collides against is read from a second `Predict` built with `smooth: false` (the original's `phys`), because the server's rewind reconstructs the plain interpolation, and a 25 ms spring would put every car ~0.3 m (at 12 m/s) off where the server has it. Our own raccoon is drawn at the latest predicted step carried on by the elapsed part of a step (zero steps behind the raw prediction), plus the decaying correction, with guards (see `Reconciler.display()` below); roof-local `lx/ly/lz/lyaw` follow the same rules, drawn raw when `mode`/`veh` changed between the two steps.
* **Clock.** cyg-web pings the clock by itself once seated: `NetClock` is just `room.serverTime` / `room.renderTime` /
  `room.clockRoundTrip`; round times (`goAt`…) are on that clock.
* **Input.** One numbered `room.sendCommand(room.input.Frame(mx, mz, throttle, steer, aim, pitch, buttons, weapon))` per
  fixed step; `room.onCommandAck` settles the predicted events (`hit` carries the command number). With the reconciler up,
  the frame goes out through `Prediction.command`, which sends it AND steps the Rust prediction with the same bytes.
* **Prediction.** `room.predictWasm(playerId, game.predict.wasm, { world })`: the `PlayerMotion` fields (named by the module itself), the `Cmd`
  input and a frozen `World` (room clock, whether the round is still frozen before GO, cars, townsfolk, loot, bins / lamp posts / manholes that differ from the static town) per
  command. A car's one-way contacts (a lamp post knocked over, a person run over) can't be read off the predicted fields, so `RaccoonStepper.outcome` re-runs the driving step by hand and reads `cyg_predict_events_*`: those posts / people leave the next frozen worlds (as they leave the server's), so the predicted car hits each once instead of again every step until the server's patch lands. Every acknowledged state (the state of exactly the acked tick; late/reordered/lost frames never move it) rolls the prediction back onto the server's player and replays the unacknowledged
  commands in the worlds they were issued in; the visible difference eases away (`Reconciler.off`, owed to the `PoseSmoother`). Nothing of the old
  TypeScript step is left: `stepEvents` recovers the sound / muzzle / pickup feedback from the field changes.
* **Train collisions.** The reconciler estimates when each command reaches the server using the server clock plus
  half a round trip. It applies the same input stamp smoothing as the room, advancing at the input cadence and
  slewing toward that estimate. The resulting time is frozen with the command so replay samples the same train pose.
* **Messages.** The room declares `#[game_room(msg = ClientMsg, server_msg = ServerMsg)]`: `ClientMsg` (`__bin_schema`) is what
  `room.msg.*` writes, `ServerMsg` (`__server_schema`) is what `room.onEnum` decodes, reshaped to the names the game already
  handles. `honk` / `taunt` / `spectate` / `gull` go out as `room.msg.*`.
* **Drops.** `onDrop` / `onReconnect` drive the "RECONNECTING…" banner; the room holds the seat 20 s
  (`allow_reconnection`), the same seat and entities come back and input numbering restarts.

## E2E

`npm run test:e2e` (needs `cargo build -p cyg-server` once; the test builds the room wasm itself, plus a `--features dev`
build for the teleport / force-a-phase messages): join, snapshot + id routing, clock vs the round's countdown, movement,
interpolation / reckon, the Rust-in-WASM prediction agreeing with the server and a forced rollback / replay, typed messages, drop + reconnect, a paw-slap `hit` verdict, trash-can and sewer
secrecy, a knock-out feed.

`npm test` also runs the live train collision probe, which creates a room after the server clock has advanced and checks the size and frequency of prediction corrections during run-overs.

## Own-player drawing

`Reconciler.display()` (the generic `PoseSmoother` of `@cyg/client/smooth`, configured with this game's `pose: { channels, angles, local, frame }`; `smooth: false` draws the plain extrapolated target) chases the unguarded target `cur + (cur - prev) * alpha` (the latest predicted step carried on by the elapsed part of a step) with a single vector-wise critically-damped follower (`FOLLOW_MS` = 30 ms, same coefficients for x/y/z/yaw/lx/ly/lz/lyaw, integrated once per frame over the frame's `dt`). The old per-axis reversal guards, `latch()` and the 9 mm/frame bleed are gone: they made an axis crawl or stall while another reversed (a turn or strafe) and stair-stepped at the 30 Hz step rate. Now a stop, wall or turn overshoots the target by at most one step and the follower rounds it off, so the per-frame step stays smooth at 60 fps. y never goes under the raw floor `min(prev.y, cur.y)`, so a jump landing never dips under the ground; yaw / lyaw follow through the short way across the seam; a mode/veh change (the roof-local frame changes) snaps lx/ly/lz/lyaw and a teleport-sized step snaps everything. `test/smoothness.test.mjs` pins all of this for the game's pose and `sdk/client/web/smooth.test.mjs` for the generic follower. `walkjump.bench.mjs` (headless Chrome over WebRTC, 8 s of walk + turn/strafe + 3 jumps, 3 runs): 0 m under the ground, 0 display reversals, 0 crawl frames (a horizontal frame step < 30% of the last) and 0-1 stair frames (2x alternation) over ~250-290 moving frames, worst frame step 0.18-0.24 m, worst frame-to-frame jerk 0.10-0.12 m. Jump/walk pops from the *server's* side came from adopting a tick's state before its frames, split over the reliable and unreliable channels, had all arrived; `cyg-client` now assembles the state per tick (see `crates/cyg-client/README.md`). `test/walkjump.bench.mjs` (run under `unshare -rn` + `tc netem`, like `scripts/netem-bench.sh`) walks and jumps over real WebRTC and reports corrections, display reversals, crawl/stair frames and dips under the ground.
