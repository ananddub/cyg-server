# Trash Panda Royale: the browser client on cyg-server

The PixiJS 3D client of [trash-panda-royale](https://github.com/pixijs/open-games/tree/main/trash-panda-royale)
(© Endel Dreyer, MIT: see `LICENSE`), with its netcode rebuilt on **cyg-web** (the wasm-bindgen client of
cyg-server). Rendering, views, HUD, audio and controls are the original's; **no Colyseus** package is used.

```sh
cargo build -p trash-panda-room --target wasm32-unknown-unknown --release
cargo build -p cyg-server
./target/debug/cyg-server --config examples/trash-panda/cyg.toml --web-port 2567 \
    --wasm target/wasm32-unknown-unknown/release/trash_panda_room.wasm   # the binary loads a room only from --wasm

cd examples/trash-panda/client
npm install                         # (bun install works too)
VITE_SERVER_URL=http://localhost:2567 npm run dev
npm run build:predict               # rebuild public/trash_panda_predict.wasm from ../predict (cargo)
npm run build                       # tsc --noEmit + vite build → dist/
npm test                            # real-server E2E (below)
```

## Layout

| path | what |
|---|---|
| `src/net/CygNet.ts` | `NetRoom`: `joinOrCreate("town")`, the flat entity-id blocks → `GameState`, the server clock (`room.serverTime`/`renderTime`), `room.interpolate()` rules + `sample()`/`reckon()`, 30 Hz `Cmd::Frame` commands (`onCommandAck`), `ServerMsg` decode via `room.onEnum`, drop / reconnect |
| `src/net/Predict.ts` | what the Colyseus `Predict` gave the game, over cyg-web: `value()`/`readAt()`, the reconciler (the Rust step in WASM through `room.predictWasm`, replayed over unacked commands, each in the world it was issued in), predicted events, predicted spawns |
| `src/net/PredictWasm.ts` | `trash_panda_predict.wasm` glue: the 27 predicted fields, the frozen `World` snapshot (`encodeWorld`), and `RaccoonStepper` (the same exports run by hand, for remote bodies and tests) |
| `src/net/stepEvents.ts` | the old step's event bits (`EV_JUMP`, `EV_FIRE`, a loot can grabbed, a stink bomb thrown…) read off `prev → next` of the 27 fields, for the game's immediate feedback |
| `src/net/wire.ts` | pure wire tables: id blocks (`room/src/ids.rs`), field names (`state.rs`), the `ServerMsg` reshaping (`msg.rs`), `Cmd::Frame` args |
| `src/client/*` | the original client (`Game.ts` only changed where it touched the SDK) |
| `src/shared/*` | what the views still read: `kinematics.ts` (event bits, stink-bomb / dropping / wheel / lamp-post helpers — **not** the player step, which is Rust now), `map.ts` loads the baked town `city.json`; `train.ts` / `zone.ts` stay pure time/data TS; `schema.ts` is plain types |
| `public/trash_panda_predict.wasm` | the built prediction module (`npm run build:predict`) |
| `test/e2e.test.mjs` | two cyg-web clients against a real `cyg-server` + the room wasm |

## How the netcode maps

* **Entities.** The room gives each kind a block of 65 536 ids (players are the client id itself). `NetRoom` routes by
  block into `state.players/cars/npcs/grenades/pickups/bins/poles/manholes/roster` and the singletons `round` / `garbage`
  (zone is flattened on the wire: `zx0…zstage`). `players`, `cars`, `npcs`, `grenades` are whole-entity secret: a raccoon
  in a trash can or the sewer simply isn't in anyone else's state (`EntityView` gone, `onRemove` fires).
* **Remote entities** are drawn `INTERP_DELAY_MS` (100) + rtt/2 behind the server clock: `room.interpolate()` rules (angles
  as radians, teleport `snap`) and `room.sample()`; NPCs and anything past the newest sample use `room.reckon()`.
* **Clock.** cyg-web pings the clock by itself once seated: `NetClock` is just `room.serverTime` / `room.renderTime` /
  `room.clockRoundTrip`; round times (`goAt`…) are on that clock.
* **Input.** One numbered `room.sendCommand(room.input.Frame(mx, mz, throttle, steer, aim, pitch, buttons, weapon))` per
  fixed step; `room.onCommandAck` settles the predicted events (`hit` carries the command number). With the reconciler up,
  the frame goes out through `Prediction.command`, which sends it AND steps the Rust prediction with the same bytes.
* **Prediction.** `room.predictWasm(playerId, trash_panda_predict.wasm, { world })`: the 27 `Raccoon` fields, the `Cmd`
  input and a frozen `World` (room clock, cars, loot, bins / lamp posts / manholes that differ from the static town) per
  command. Every acknowledged state rolls the prediction back onto the server's player and replays the unacknowledged
  commands in the worlds they were issued in; the visible difference eases away (`Reconciler.off`). Nothing of the old
  TypeScript step is left: `stepEvents` recovers the sound / muzzle / pickup feedback from the field changes.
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
