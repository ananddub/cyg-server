# CYG Netcode Primitives: Colyseus-0.18-class DX in Rust + Wasm

Status: proposal. Complements (does not replace) `architecture-dx-simplification.md`. Everything under "After" is proposed API; "Before" reflects the current tree (`GameRoom` trait in `engine-sdk/src/room.rs`, `#[predict_step]` in `cyg-shared-engine-macros`, `MapTracker`, `cyg.toml` `[features] rewind`).

## 0. Verdict on the Codex doc

Codex's plan is directionally right (one package, named collections, one TS package, auto-delivered predictor) but it stays *structural*: it merges crates and artifacts and stops short of defining the **netcode primitives** that make Colyseus 0.18 feel good (`defineInput`, `reconciler`, `setFixedTimestep`, `allowRewindState`). Two changes I would make to it:

1. **Ship one `.wasm`, not two guest builds.** Codex keeps two isolated Cargo invocations (`--features room` / `--features predict`) and two artifacts. That keeps the "two wasm targets" cost. A single module can export both ABIs; the browser only needs to satisfy its imports with stubs (see §1). The predict-only slice, if wanted for size/secrecy, is *derived* by `cyg build` post-link (tree-shake from predict exports), never authored.
2. **Make input a first-class typed channel, and make prediction a property of the room, not a parallel program.** The sim step is declared once, tied to the input type, and both `cyg-server` and `@cyg/client` drive it. This is what Colyseus gets for free via shared JS.

## 1. CYG vs Colyseus: how to "write once, run twice" in Rust

Colyseus shares code because both ends are JS. The Rust-equivalent is not "share a crate and compile it twice"; it is **share one compiled module** and give each side a different *driver*:

```
                    game.wasm  (one cargo build, one crate)
        ┌────────────────────────────────────────────────────┐
        │ pure sim:  step_player(&mut Player, &Input, &Ctx)   │
        │ state schema (derive State)                         │
        │ exports: cyg_room_*  (authoritative lifecycle)      │
        │          cyg_predict_* (step, snapshot, restore)    │
        └──────────────┬─────────────────────┬────────────────┘
        cyg-server (wasmtime)          @cyg/client (browser)
        real host imports              stub imports (trap if called)
        calls cyg_room_*               calls cyg_predict_* only
        fixed timestep + input queue   reconciler + interpolation
```

- Browser instantiates the module with an import object **generated from `WebAssembly.Module.imports(mod)`**: every host import becomes a stub that traps. The predict exports never reach them (enforced: `cyg build` statically verifies the call graph from `cyg_predict_*` roots reaches no import; build fails otherwise). This kills the "empty import object vs. room imports" problem that motivated two builds.
- Download: the join/matchmake response carries `{ wasmUrl, hash }`; the client fetches and caches by hash automatically (replaces `room.predictWasm(me, "/predict.wasm")`). Optional `[client] slice = true` in `cyg.toml` makes `cyg build` emit `game.predict.wasm` by tree-shaking from predict roots (smaller download, server-only logic and tables not shipped). It is a build output, invisible to the developer, referenced by the same hash manifest.
- Determinism: sim uses only the `Ctx` (`dt`, `tick`, seeded `rng`) and state; no `std::time`, no HashMap iteration order dependence (`FxHash` + ordered `EntityMap`). `cyg test` replays recorded input logs natively and in wasmtime and in a wasm-in-node harness and diffs state hashes (extends existing `cyg_web_parity.test.mjs`).
- Fixed-point/float: same wasm binary on both sides eliminates compiler-divergence; remaining risk is host float NaN canonicalization, which wasm already specifies deterministically except NaN payloads. Document and lint `f32` NaN usage.

Result: **1 crate, 1 cargo build, 1 artifact** (optionally 1 derived slice), 1 `cyg.toml`.

## 2. First-class primitives

### 2.1 Server: fixed timestep + typed input queue (`defineInput`)

Fixed timestep already exists (`tick_rate`, `on_tick`). Promote it:

- `tick_rate` in `cyg.toml` (or `#[game_room(tick_rate = 30)]`). The host runs `step` at a fixed dt with an accumulator; `on_tick` is replaced by `#[fixed_update]` whose `ctx.dt` is constant (never wall-clock).
- Inputs are a typed enum/struct with `#[derive(Input)]`, declared once. Host stores a per-client ring buffer keyed by client **input sequence number** (u32 monotonic, assigned by `@cyg/client`).
- Per tick, for each client the host dequeues exactly one input (`bufferMaxSize` policy: `drop_oldest | drop_newest | repeat_last`) and calls the `#[input]` handler. Missing input → `Default`/repeat-last (configurable). The server records `last_processed_seq` per client and writes it into the replicated state header (`ack_seq`, plus ack tick) so the client reconciles without a bespoke message.
- `sanitize` is a method on the input type, run before queueing: `fn sanitize(&mut self) -> Result<(), Reject>` (clamp, finite check, rate limit). A rejected input is counted; N rejects kicks.

### 2.2 Client: prediction & reconciliation (`Predict.reconciler`)

`@cyg/client` owns the loop (backed by `cyg-web`/`cyg-client`'s existing `predict.rs`, `sim_reconciler.rs`):

1. `room.input()` returns a typed sender. `input.send(cmd)` stamps seq, sends on the unreliable-sequenced channel with redundancy (last 2-3 inputs piggybacked; cheap and removes most input loss), and pushes to the pending buffer.
2. `reconciler.tick(dt)` accumulates real dt, steps the wasm sim at the server's tick_rate (same fixed dt ⇒ identical results), applying local inputs immediately to the predicted copy. Sub-tick leftover is exposed as `alpha` for render interpolation (already how sub-tick prediction works).
3. On every server patch: take `ack_seq`; drop acked inputs; **restore** authoritative state for the predicted entities; **replay** unacked inputs through `cyg_predict_step`. If |error| < `epsilon` skip; if < `smoothDist` blend visual offset out over `smoothMs` (existing `smoothing.rs`); else snap.
4. Only entities marked `#[predict]` are predicted (the local player + owned entities, e.g. a car the player drives). Everything else is snapshot-interpolated with a configurable `interpDelayMs` (≈2 ticks) in `room.state.<collection>.interp(id)`.

### 2.3 Server: lag compensation / rewind (`allowRewindState`)

- Declare on the field: `#[rewind(ms = 500)] pub players: EntityMap<Player>` — the host snapshots only fields tagged `#[rewind]` (e.g. `pos`, `radius`, `rot`) into a ring buffer each tick (struct-of-arrays, delta-free; 30Hz × 500ms = 15 frames, tiny). Existing `[features] rewind = true` becomes derived from this attribute.
- Use: `ctx.rewind(client)` computes the target tick = `server_tick - rtt/2 - client_interp_delay` (clamped to `max`), and gives a scoped view:
  ```rust
  ctx.rewound(client, |past| { past.players.iter().find(|p| ray_hits(..)) })
  ```
  `past` is a read-only `&State` with rewound `#[rewind]` fields; the closure form makes it impossible to mutate or leak past state. Client interp delay and clock offset are already known to the host from the time sync (`OP_TIME`).

## 3. Exact developer syntax

### 3.1 State & named collections (fixes flaws 2, 3)

**Before** (flat IDs, separate predict structs):
```rust
#[derive(AutoSync)]
struct TownRoom {
    #[sync] players_st: MapTracker<PlayerSt>,   // ids 0..999 by convention
    #[sync] cars_st:    MapTracker<CarSt>,      // ids 1000..1999 by convention
    #[view] view: StateView,
}
// + sim::predict::{World, Raccoon, Cmd}, + copy_sim_to_state(...)
```
```ts
if (id < 1000) addPlayer(id); else if (id < 2000) addCar(id - 1000);
```

**After**:
```rust
// src/state.rs
use cyg::prelude::*;

#[derive(State, Default, Clone)]
pub struct Player {
    #[predict] #[rewind] pub pos: Vec2,
    #[predict]           pub vel: Vec2,
    #[rewind]            pub radius: f32,
    #[private]           pub inventory: Vec<Item>,      // owner-only via StateView field tag
    pub name: String,
}

#[derive(State, Default, Clone)]
pub struct Car { #[predict] pub pos: Vec2, #[predict] pub heading: f32, pub driver: Option<EntityKey<Player>> }

#[derive(RoomState, Default)]
pub struct Town {
    #[collection(id = 1)] #[rewind(ms = 500)] pub players: EntityMap<Player>,
    #[collection(id = 2)]                     pub cars:    EntityMap<Car>,
    #[global]                                 pub round:   RoundSt,
}
```
`#[predict]` on a field is the single source of truth: the derive generates the wire schema, the browser predicted view (`PredictState`), and restore/snapshot code. No `copy_sim_to_state`, no `PredictWorld` hand-copy: read-only non-`#[predict]` data the step needs is declared `#[predict(world)]` (static/replicated context such as walls) and is delivered as the frozen world. Keys are `(collection, local_id)` so `players[7]` and `cars[7]` never collide (wire design: Codex §2).

### 3.2 Pure simulation step (flaws 1, 3)

```rust
// src/sim.rs  — no cfg, no feature gates, no separate crate
use cyg::prelude::*;
use crate::state::*;

#[derive(Input, Clone, Copy, Default)]
pub struct Move { pub dir: Vec2, pub sprint: bool }

impl Move {
    pub fn sanitize(&mut self) -> Result<(), Reject> {
        self.dir = self.dir.finite_or_zero().clamp_len(1.0); Ok(())
    }
}

#[sim_step]                                   // exported as cyg_predict_step and used by the server
pub fn step_player(p: &mut Player, cmd: &Move, ctx: &SimCtx<Town>) {
    let speed = if cmd.sprint { 6.0 } else { 4.0 };
    p.vel = cmd.dir * speed;
    p.pos = ctx.world().walls.slide(p.pos, p.vel * ctx.dt, p.radius);
}
```
`SimCtx` provides `dt`, `tick`, `rng()` (seeded by tick+entity), and `world()` read-only.

### 3.3 Room (flaw 4: one `impl`)

**Before**: `impl GameRoom for TownRoom { on_join, on_tick, ... }` plus a separate inherent `impl TownRoom { fn on_chat(..) }`.

**After**:
```rust
// src/room.rs
#[game_room(state = Town, tick_rate = 30, input = Move, max_clients = 16)]
impl TownRoom {
    #[on_create]
    fn create(&mut self, ctx: &mut Ctx) { ctx.set_interest(Radius(80.0)); }

    #[on_join]
    fn join(&mut self, ctx: &mut Ctx, client: Client, opts: JoinOpts) {
        let id = self.state.players.insert_for(client, Player { name: opts.name, ..default() });
        ctx.view.show_all(client, self.state.players.key(id));   // owner sees private fields
    }

    #[on_leave]
    fn leave(&mut self, _ctx: &mut Ctx, client: Client) { self.state.players.remove_for(client); }

    /// Called once per client per tick with the dequeued, sanitized input.
    #[on_input]
    fn input(&mut self, ctx: &mut Ctx, client: Client, cmd: Move) {
        let world = self.state.world_view();
        if let Some(p) = self.state.players.get_for_mut(client) { step_player(p, &cmd, &ctx.sim(&world)); }
    }

    #[on_message]
    fn shoot(&mut self, ctx: &mut Ctx, client: Client, msg: Shoot) {
        let hit = ctx.rewound(client, |past| past.players.ray_cast(msg.origin, msg.dir));
        if let Some(id) = hit { self.state.players[id].hp -= 25; }
    }

    #[fixed_update]
    fn update(&mut self, ctx: &mut Ctx) { self.state.cars.iter_mut().for_each(|c| step_car(c, ctx.dt)); }
}
```
Because `#[on_input]` mostly just calls the sim step, `#[game_room]` auto-wires it when the room declares `input = Move` and the state has a `#[sim_step]` for the entity (`auto_step = true`), reducing the common case to zero lines. `#[on_message]` handlers share the same impl block (macro rewrites into the trait impl + dispatch table; existing `dispatch_msg!` stays as the lowering target).

`cyg.toml`:
```toml
name = "town"
[server]  tick_rate = 30
[build]   package = "."          # one crate, one wasm
[client]  slice = false          # true => derived predict-only slice
```
`cyg-server` with no flags reads `./cyg.toml`, resolves the wasm from `target/.../game.wasm` (or a built manifest `cyg.build.json` with hash); `--wasm` remains an override (flaw 5).

### 3.4 TypeScript client (`@cyg/client`)

```ts
import { connect } from "@cyg/client";
import type { Town, Move, Shoot } from "./cyg.generated";   // emitted by `cyg build`

const room = await connect<Town>("ws://localhost:2567", "town", { name: "dub" });
// wasm sim is fetched+cached by hash from the join response; no predictWasm() call

const input = room.input<Move>();
const me = room.predict(room.state.players, room.selfId);    // predicted entity handle

room.onFrame((dt, alpha) => {
  const dir = readKeys();
  input.send({ dir, sprint: keys.shift });       // stamps seq, redundancy, queues for replay
  me.tick(dt);                                    // fixed-step accumulator + reconcile on patches
  draw(me.render(alpha));                         // predicted + smoothed + sub-tick interpolated

  for (const [id, p] of room.state.players.interpolated(alpha))   // remote: snapshot interp
    if (id !== room.selfId) drawRemote(p);
  for (const [id, c] of room.state.cars) drawCar(c);              // named collection, no id bands
});

room.state.players.onAdd((p, id) => spawn(id, p), { existing: true });
room.send<Shoot>({ origin, dir });
```
The low-level equivalent of Colyseus' `new Predict.reconciler({input, step})` is `room.reconciler({ input, entity })`; `room.predict(...)` is sugar for the common case. Under the hood: `@cyg/client` = thin TS over `cyg-web` (flaw 5: `cyg.js` becomes a re-export shim then is removed).

## 4. Phased roadmap (non-breaking, each phase green on `cargo test --workspace` + `cyg_web_parity.test.mjs`)

**Phase 0 — Baseline & stabilize (1 wk).** Commit the in-flight worktree (cyg-web link.rs, predict.rs). Freeze golden vectors: wire bytes, predictor replay, state-hash replays from trash-panda. Add a CI job that runs these on every phase.

**Phase 1 — `engine-sdk`: input channel + fixed step (additive).** Add `Input` trait, per-client ring buffer, `ack_seq` in state header, `#[on_input]` hook on `GameRoom` as an optional default method. `on_tick` unchanged. Host (`engine-server`/`engine-wasm`) gains input dequeue + fixed accumulator behind `input = ...` config; absent ⇒ legacy behavior. Tests: buffer policies, sanitize, ack roundtrip, determinism under jittered wall-clock.

**Phase 2 — `engine-sdk-macros`: unified `#[game_room]`.** Accept `impl` with `#[on_*]`/`#[on_message]`/`#[on_input]`/`#[fixed_update]`; lower to existing `GameRoom` impl + `dispatch_msg!`. Keep old trait form compiling (macro detects `impl GameRoom for`). Update `ui/*.stderr` fixtures. Flaw 4 done.

**Phase 3 — Named collections + `#[derive(State)]`.** `EntityMap<T>`, `(collection, key)` ids, `RoomState` derive generating schema, `StateView` keys, TS descriptors (Codex §2 wire envelope, negotiated by protocol; legacy v1 flat ids stay). `#[predict]` field attr emits the `PredictState`/`PredictWorld` impls. Migrate one example collection at a time; delete id-band code last. Flaws 2, 3.

**Phase 4 — Single artifact + `cyg` CLI.** Export `cyg_room_*` and `cyg_predict_*` from one module (`#[sim_step]`); `cyg build` builds the single package once, verifies predict call graph reaches no imports, writes `cyg.build.json` (hash, schema hash, ABI) and optional slice. `cyg dev` keeps legacy `room/`+`predict/` discovery. `cyg-server` reads `cyg.toml`/manifest by default; `--wasm` stays as override. Flaws 1, 6, 5(config half).

**Phase 5 — `cyg-web` / `@cyg/client`: reconciler & predicted handles.** Stub-import instantiation, hash-cached module fetch from join response, `room.input()`, `room.reconciler()`, `room.predict()`, `interpolated()`, typed `cyg.generated.d.ts`. Reuse `cyg-client` `sim_reconciler`/`smoothing`. Keep `predictWasm()` as deprecated alias for one release. Flaw 5 (SDK half), 6.

**Phase 6 — Rewind.** `#[rewind(ms)]` attribute drives host ring buffer; `ctx.rewound(client, ..)`; replace `[features] rewind` flag; verify against existing hitscan tests with 600→500 ms parameterization.

**Phase 7 — Migrate Trash Panda & delete legacy.** Collapse `sim/room/predict` into one crate; confirm identical replay hashes vs Phase 0 goldens; remove id bands, `copy_sim_to_state`, `cyg.js`, second wasm. Add scaffold `cyg new` producing the §3 layout.

**Ordering rationale:** 1→2 give the biggest DX win with no wire change; 3 is the only wire-format change and is negotiated; 4–5 are tooling/client and can proceed in parallel with 3 as long as `#[predict]` codegen lands first; 6 is independent after 3; 7 is the proof.

## 5. Risks / open questions

- **Server logic shipped to browsers** in single-artifact mode: mitigated by slice build + call-graph check; default `slice = true` for production builds.
- **Stub-import trap risk:** a predict path that transitively calls a host import (e.g. logging) must be a build error, not a runtime trap; use a `cyg-log` that is a no-op in predict context.
- **Wire change in Phase 3** is the highest-risk step; keep v1 until golden and cross-client fixtures pass, negotiate by capability bit.
- **Input redundancy vs bandwidth:** make redundancy count configurable; measure with `cyg-loadtest`.
- **Open:** do we keep `EntityMap` ids server-assigned only, or allow stable game-assigned keys (needed for the "player 7 / car 7" parity example)? Recommendation: both, via `insert(key, v)` and `spawn(v) -> key`.
