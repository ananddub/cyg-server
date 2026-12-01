# CYG Architecture and Developer Experience Simplification Plan

## Decision

Make a single Cargo package the default unit of game development and a versioned build manifest the unit of deployment. Build two isolated guest artifacts from that package when prediction is enabled. Give room state typed, named collections and derive replication and prediction from the same gameplay fields. Publish a single TypeScript SDK backed by the existing Rust client core. Developers write a simulation step, declare what the browser can see and predict, and use the generated room contract to join and play.

The server package is the workspace root (`src/main.rs`), with hosting and execution under `crates/engine-server` and `crates/engine-wasm`. The example packages live under `examples/trash-panda/{sim,room,predict}`. This proposal reflects the inspected worktree, including the in-progress CLI and web client. All “after” snippets specify proposed APIs. The “before” snippets are current API extracts or minimal versions of current patterns.

Colyseus provides the reference for observable named collections, SpacetimeDB for generated client access and keyed change callbacks, and Convex for subscriptions as explicit lifetime-bearing client handles. Hathora's room and process deployment model informs keeping deployment concerns outside game code. Photon Fusion supplies the authoritative snapshot and replay comparison. CYG retains its fixed-tick room model and binary replication. [Colyseus](https://docs.colyseus.io/state) · [SpacetimeDB](https://spacetimedb.com/docs/clients/connection/) · [Convex](https://docs.convex.dev/client/react/overview) · [Hathora deployment whitepaper](https://22776178.fs1.hubspotusercontent-na1.net/hubfs/22776178/Code%20Wizards%20x%20Hathora-Whitepaper.pdf) · [Photon Fusion](https://doc.photonengine.com/fusion/v2/concepts-and-patterns/fusion-update-loop)

## 1. One game package and isolated guest builds

### Diagnosis and constraints

Trash Panda has a shared simulation library, an authoritative room guest, and a browser guest whose `predict/src/lib.rs` forwards into the shared step. Both guests target the same `wasm32-unknown-unknown` triple. The cost comes from two guest builds, feature sets and artifact names, plus three manifests. `crates/cyg/src/builder.rs` currently builds each discovered guest crate independently. Wasmtime provides CYG host imports through its linker. The browser prediction loader ordinarily instantiates with an empty import object. A Wasm module must resolve imports at instantiation even if the caller plans to invoke only one export. Neither deployment needs WASI for this design. A WASI dependency adds environmental capabilities the runtime would have to supply and falls outside the portable predictor contract.

### Design and syntax

**Before**

```text
sim/src/predict.rs    # step implementation and prediction data
room/src/lib.rs       # #[game_room] exports and authoritative handlers
predict/src/lib.rs    # #[predict_step] forwarding wrapper
```

```rust
use cyg_shared_engine::predict_step;
use trash_panda_sim::predict::{Cmd, Raccoon, World, predict_step_fn};

#[predict_step]
fn step(raccoon: &mut Raccoon, cmd: &Cmd, world: &World) {
    predict_step_fn(raccoon, cmd, world);
}
```

**After**. Use one package with `src/lib.rs`, `src/state.rs`, `src/sim.rs`, and `src/room.rs`. The scaffold includes this library configuration and the modules below.

```toml
[lib]
crate-type = ["cdylib", "rlib"]

[features]
default = ["room"]
room = ["engine-sdk/room"]
predict = ["engine-sdk/predict"]
```

```rust
// src/lib.rs
mod sim;
mod state;
#[cfg(feature = "room")]
mod room;

// src/sim.rs
use crate::state::{Command, PlayerMotion};
use engine_sdk::predict_step;

#[cfg_attr(feature = "predict", predict_step)]
pub fn step_player(motion: &mut PlayerMotion, cmd: &Command) {
    let Command::Move { dx } = *cmd;
    let dx = if dx.is_finite() { dx.clamp(-1.0, 1.0) } else { 0.0 };
    motion.x += dx * 0.1;
}
```

The SDK keeps codec and schema derives available with default features disabled. The authoritative build uses `--no-default-features --features room`; the predictor uses `--no-default-features --features predict`, in separate Cargo invocations. Native tests use the room feature and the shared step directly. The macro exports prediction entry points only for the prediction Wasm build. If both game features are accidentally enabled for a guest build, reject it at compile time. Host-side test builds may compile both feature sets when no duplicate exports are emitted. Validate real artifacts by parsing section metadata and import/export lists. Server Wasm must match the host ABI. Browser Wasm must have no imports or start function and only approved prediction exports and memory, subject to configured limits. This checks capability and ABI, while code review and artifact inspection still matter for embedded data.

### Roadmap and tradeoffs

1. Split room-only imports and room export glue from shared codec and derive features in `engine-sdk` and `cyg-shared-engine`. Add one-package fixtures for native tests and both Wasm builds.
2. Add an explicit unified build mode to `cyg`. Read actual `compiler-artifact` paths from Cargo JSON and stage each output before the next build can overwrite it, or use independent target directories. Stamp the build from both outputs, the shared schema and effective simulation parameters. Diagnose missing targets, bad feature combinations and unexpected imports at build time.
3. Keep legacy `room/` and `predict/` discovery during migration. Migrate Trash Panda last so both layouts exercise the same golden and guest-host tests. A large shared simulation crate remains a sensible optional library when multiple games or offline tools use it.

Two independent link graphs preserve dead-code elimination and constrain distribution of server-only logic. They still cost two links. Measure cold and incremental builds and cache by inputs and toolchain. Cargo may rebuild feature-dependent units even when the shared source is unchanged. Native-only dependencies belong behind the room feature and must still satisfy the guest target when pulled into the room.

## 2. Named typed collections through storage, visibility and wire

### Diagnosis and constraints

The SDK already has multiple trackers, and `AutoSync` already flushes them. Each `MapTracker<T>` in `state/tracker.rs` owns a typed map. The flat namespace appears after those maps serialize entity operations and in the entity-keyed visibility API. Trash Panda's `room/src/ids.rs` and client `net/CygNet.ts` compensate with ID bands and field dispatch. The existing `cyg-web` `CollectionView` represents nested schema collections by reference. Named room collections need identity through replication, visibility, prediction and callbacks.

### Design and syntax

**Before**

```rust
#[derive(AutoSync)]
struct TownRoom {
    #[sync]
    players_st: MapTracker<PlayerSt>,
    #[sync]
    cars_st: MapTracker<CarSt>,
    #[view]
    view: StateView,
}
```

```ts
raw.state.onAdd((view, id) => added(id, view), true);
raw.state.onRemove((_view, id) => removed(id));
```

**After**

```rust
#[derive(Default, CygState)]
pub struct TownState {
    #[collection(id = 1)]
    pub players: EntityMap<Player>,
    #[collection(id = 2)]
    pub cars: EntityMap<Car>,
}
```

```rust
// Inside a room hook with its per-client visibility view.
let state = &mut self.state;
state.players.insert(7, Player::default());
state.cars.insert(7, Car::default());
view.show(client.id(), state.players.key(7));
```

```ts
const unlisten = room.state.cars.onAdd((car, id) => spawnCar(id, car),
                                       { existing: true });
const player = room.state.players.get(room.selfId);
// Dispose with the rendering system.
unlisten();
```

Rust map methods accept collection-local `i32` keys. `key` yields a typed `EntityKey<T>` whose erased representation contains the collection ID and local key. The engine tracks a separate incarnation on insert after removal or visibility re-entry. Collection IDs are explicit, stable nonzero `u16` values. The generated contract reserves removed IDs, rejects duplicates, and carries scalar types, field IDs, visibility and optionality. Avoid implicit renumbering when fields or collections move. Model room globals with typed singleton slots and shared metadata in the same descriptor, so Trash Panda's round and garbage state can lose their reserved entity IDs.

Negotiate a new room state format before any patches. A snapshot or delta envelope carries room state epoch and tick; each length-delimited collection block carries collection ID and operation count. Entries carry local key and incarnation; field updates reuse existing binary encoders and reliable/unreliable field partitioning. Use a separate operation for an authoritative remove or visibility exit. Add/remove, initial fields and view-grant/revoke transitions are reliable. Apply unreliable fields only to a known incarnation, with a per-field tick watermark and a valid visibility epoch for restricted fields. Advance the visibility epoch on revocation so delayed unreliable packets cannot restore revoked fields. On snapshot, replace the baseline and invalidate previous epochs. Reject malformed sizes before allocation and skip only negotiated optional collection/field extensions at length-delimited boundaries. A descriptor mismatch outside negotiated compatibility fails before the state is interpreted.

Key all `StateView` grants, baselines, references and client caches by collection plus local key where applicable. Maintain default-deny entity filtering and field-tag visibility. Filter before serialization, including first snapshots and reconnects. Scoped references resolve in the receiving client's visible graph. Callbacks fire after the whole applicable patch is installed. `onAdd` can enumerate existing rows once in key order at subscription. `onRemove` receives a final readable snapshot. After removal, retained live views cannot resolve a later incarnation at the same key. Typed access stays backed by the Rust client cache; share handles and avoid regenerating complete JS maps per tick.

### Roadmap and tradeoffs

1. Introduce scoped keys, typed collection descriptors and schema fixtures in `engine-sdk`, macros and `engine-schema`. Reuse tracker buffers and view logic. Explicitly test overlapping keys and entity refs, including IDs that previously meant nested schema objects.
2. Add scoped patch envelope handling in `cyg-wire`, the guest flush path and `cyg-client`. Negotiate by protocol and room capability. Legacy rooms retain their v1 stream. Scope-aware rooms require a compatible client unless a game explicitly supplies a collision-free v1 mapping. Avoid per-client dynamic flattening.
3. Expose typed maps, singletons and subscriptions in `cyg-web` and the package facade. Migrate the example collection by collection and delete range dispatch only after the canonical browser and replay fixtures pass.

Headers and incarnation tags add bytes, with collection headers amortized over batched operations. Tracking incarnation and field watermarks adds memory for visible keys. Measure sparse and dense patch sizes and warm tick allocations. Use bounded counters with serial-number comparisons or force an epoch reset before rollover. Interest loss, remove/reinsert, packet reordering, late subscribers and room leave need explicit fixtures.

## 3. One source of truth for simulation fields

### Diagnosis and constraints

Trash Panda stores `PlayerRt` around simulation state and projects into `PlayerSt` via `fill_player_st` in `room/src/game.rs`. Its shared `Raccoon` already is the simulation type and derives `PredictState`. `World` in `sim/src/predict.rs` describes a separate, bounded input to the simulation, with browser-side packing and field tables in `PredictWasm.ts`. Removing the projection should preserve distinct authority, visibility and rollback lifetimes. Rust layout can contain padding, addresses and target-specific details. The current prediction ABI uses f32 lanes; that representation cannot round-trip every i32 or f64.

### Design and syntax

**Before**

```rust
#[derive(Clone, Copy, Default, PartialEq, PredictState)]
struct Motion { x: f32 }

#[derive(Clone, Default, PartialEq, StateSync)]
struct PlayerSt { #[sync(unreliable)] x: f32 }

fn sync_player(out: &mut PlayerSt, motion: &Motion) {
    out.x = motion.x;
}
```

**After**. Declare the motion fields once. An explicit inline field group keeps hostless simulation independent of room-only types.

```rust
use engine_sdk::{CygEntity, CygInput};

#[derive(Clone, Copy, Default, PartialEq, CygEntity)]
pub struct PlayerMotion {
    #[entity(id = 1, unreliable, predict)]
    pub x: f32,
}

#[derive(Clone, Default, PartialEq, CygEntity)]
pub struct Player {
    #[entity(flatten, base = 16)]
    pub motion: PlayerMotion,
    #[entity(id = 1)]
    pub name: String,
    pub last_processed_command: u32,
}

#[derive(Clone, Default, PartialEq, CygEntity)]
pub struct Car {
    #[entity(id = 1, unreliable)]
    pub x: f32,
}

#[derive(Clone, Copy, CygInput)]
pub enum Command { Move { dx: f32 } }
```

The room owns `EntityMap<Player>` as canonical storage and passes `&mut player.motion` to the step. Generated code uses the field group to encode changes directly and derive the browser prediction mapping. The flattened field ID is `base + child_id`. Generate stable public names from the declared child fields, with explicit rename support and compile/build-time collision validation. Unannotated members are local. The replicated baseline stores only encoded or typed replicated fields and excludes server-only runtime objects. Large local sidecars can be held separately by key to keep hot rows small.

Replicate through generated, little-endian field codecs and caller-owned output buffers. A generic `get_mut` may mark an entire row as a dirty candidate; diff it against its compact baseline. Provide tracked field mutation paths only where measurement warrants them. Use writes into preallocated wire/memory buffers and borrow byte slices where encoding permits. Each Wasm instance owns linear memory, so browser/runtime transfer and socket I/O still move bytes. Avoid casting the authoritative struct wholesale. For predictor ABI v2, generate fixed offsets, exact-width little-endian lanes with explicit validity for optional values, a layout hash, and bounded byte spans; use direct typed memory views only where alignment, endianness and lifetimes permit. Keep v1 f32 predictor compatibility through the old loader. Define float correction metadata, including angle wrapping, and an explicit non-finite policy. Normalize invalid external inputs before stepping.

Prediction fields must either be visible to the controlling client or have an explicit nonsecret default in the prediction contract. A bounded `PredictWorld` can stay as a separate declaration when it represents a true read-only input. Generate its codecs and TypeScript shapes, and support explicit named projections from the client's visible collections. A projection declares field selection, bounds and stable selection order. Stateful collision inputs use the approved visible subset; authoritative collision logic can consult hidden data and correct the client. Game-specific rules such as selecting nearby cars and applying special vehicle geometry remain game logic. Introduce the binary typing and generated packing before automating those selections.

### Roadmap and tradeoffs

1. Share codec and field metadata generation across `engine-sdk-macros`, `cyg-macro-support` and `cyg-shared-engine-macros`. Add compound layout tests, invalid prediction fields, large integer round trips and visibility rejects. Preserve existing derive APIs.
2. Generate a compact baseline and a prediction descriptor for inline groups. Implement the v2 buffer contract in `cyg-web` and the client core. Validate pointers and bounds at the boundary and reacquire views after potential memory growth.
3. Migrate a small player fixture, then Trash Panda's motion fields. Compare native, guest room and browser prediction against golden fixtures. Migrate cars and world inputs when their fields and semantics align. Keep intentional projections where domains differ, such as public roster summaries, quantized positions or owner-only loadout data.

Removing an entity shadow eliminates one game-level copy, while baseline storage and rollback history still carry a cost. Bound history by commands, bytes and replay time. Store explicit per-command world snapshots or shared immutable revisions with clear eviction rules. Dynamic state such as strings may allocate when changed. Report steady-state allocations separately from joins, inserts and schema initialization.

## 4. One annotated room implementation

### Diagnosis and constraints

`engine-sdk-macros/src/game_room.rs` consumes a trait implementation, inserts default `Options`, emits ABI glue and routes configured typed messages to inherent methods. Trash Panda uses an inherent typed `on_message` match and a separate `impl GameRoom` for lifecycle. The inspected path uses macro options (`msg`, `backend`) and method names. Treat method-level routing attributes below as new syntax. An inherent impl cannot use a stable inherent associated type as its public contract; the attribute must consume the `type Options` item before Rust sees it.

### Design and syntax

**Before**

```rust
impl TownRoom {
    pub fn on_message(&mut self, ctx: &RoomContext, client: Client, msg: ClientMsg) {
        // Match the decoded enum and dispatch.
    }
}

// Inherent `#[cyg::room(max_clients = 16)]` form infers input/msg/options from the `#[on_*]` signatures and
// announces `server_msg` lazily (first `send_bin`/`broadcast_bin`); this trait form still takes explicit keys.
#[game_room(input = Cmd, msg = ClientMsg, max_clients = 16)]
impl GameRoom for TownRoom {
    type Options = TownOptions;
    fn on_create(&mut self, _ctx: &RoomContext) { self.create_world(); }
}
```

**After**. The macro consumes lifecycle declarations, dispatch selectors and the options item. Methods without routing annotations or lifecycle names remain ordinary inherent helpers.

```rust
use engine_sdk::{game_room, Client, CygBackend, CygMessage, RoomContext};
use crate::{sim::step_player, state::{Command, Player, TownState}};

#[derive(CygMessage)]
enum ClientMsg { Honk }

#[derive(CygBackend)]
enum BackendMsg { Rotate }

#[derive(Default)]
pub struct TownRoom { state: TownState }

#[game_room(name = "town", state = state, input = Command,
            msg = ClientMsg, backend = BackendMsg, max_clients = 16,
            predict(players = step_player))]
impl TownRoom {
    type Options = ();

    fn on_join(&mut self, _ctx: &RoomContext, client: Client, _: ()) {
        self.state.players.insert(client.id(), Player::default());
    }

    fn on_leave(&mut self, _ctx: &RoomContext, client: Client, _: bool) {
        self.state.players.remove(client.id());
    }

    fn on_command(&mut self, _ctx: &RoomContext, client: Client, _seq: u32, cmd: Command) {
        if let Some(player) = self.state.players.get_mut(client.id()) {
            step_player(&mut player.motion, &cmd);
        }
    }

    #[on_message(ClientMsg::Honk)]
    fn honk(&mut self, _ctx: &RoomContext, _client: Client) {}

    #[on_backend(BackendMsg::Rotate)]
    fn rotate(&mut self, _ctx: &RoomContext) {}
}
```

The sample applies commands at the engine's command hook. Games with an explicit tick queue can enqueue the typed command and call the same step from `on_tick`. The macro emits a conventional `impl GameRoom` plus inherent handler methods and reuses the existing ABI emitter. A lifecycle hook keeps its trait signature with the explicit exception of typed `on_command` when `input` is configured. Generate a decode shim for the byte-oriented host ABI and acknowledge command sequence at the state that incorporates the command. Follow current plugin and raw fallback behavior. Route handlers with generated enum matching. Unit variants take no payload, named variants add declared fields in declaration order and route via normal Rust type checking. Reserve `on_message_raw` and `on_backend_event` for fallback. Preserve `cfg` conditions on both method and route. Unhandled or conditionally disabled variants follow the configured fallback. Preserve lifecycle defaults, options serde, backend source authentication and room auto-sync timing.

### Roadmap and tradeoffs

1. Normalize legacy trait and new inherent forms into one macro representation. Extract hook/handler selection from export generation and preserve host symbols and ABIs.
2. Add macro pass/fail fixtures for wrong signatures, duplicate selectors, invalid selectors, conflicting hooks, cfg declarations and generic impls. Initially restrict exported room impls to concrete types and one exported room per artifact, consistent with fixed symbols.
3. Exercise auth, plugin interception, malformed messages, timer, backend routing, reconnect and final snapshots through native and guest paths before changing the scaffold. Keep old syntax supported through the migration.

The macro has a larger signature-validation surface. Emit errors at the user method or attribute span. Leave unrestricted helper impls available for systems split across source files. Maintain use of Rust's compiler for payload checks and duplicate symbol validation at build packaging.

## 5. One TypeScript package and one config path

### Diagnosis and constraints

The handwritten `sdk/client/web/cyg.js` and the wasm-bindgen output under `sdk/client/web/pkg/` coexist. Trash Panda already imports the wasm-bindgen package by relative path and adds its own facade. `cyg` discovers project files and generates some declarations using a scratch native crate and explicit `dts_types`. Root `src/main.rs` loads the engine config but selects the default guest from the CLI flag. Build already emits a sibling-path deploy config, while dev passes `--wasm`.

### Design and syntax

**Before**

```ts
import init, { Client } from "../../../../../sdk/client/web/pkg/cyg_web.js";
await init();
const client = new Client(baseUrl);
const raw = await client.joinOrCreate("town", JSON.stringify({}));
```

```sh
cyg-server --config examples/trash-panda/cyg.toml --wasm target/wasm32-unknown-unknown/release/trash_panda_room.wasm
```

**After**

```ts
import { createClient } from "@cyg/client";
import { town } from "./cyg.generated";

const client = await createClient({ endpoint: window.location.origin });
const room = await client.joinOrCreate(town, {});
room.send({ kind: "Honk" });
```

The generated public types for the examples above have this shape.

```ts
type Player = Readonly<{ x: number; name: string }>;
type Car = Readonly<{ x: number }>;
type Command = { kind: "Move"; dx: number };
type ClientMessage = { kind: "Honk" };
type Unsubscribe = () => void;

interface EntityMapView<T> extends Iterable<readonly [number, T]> {
  get(id: number): T | undefined;
  onAdd(fn: (entity: T, id: number) => void,
        options?: { existing?: boolean }): Unsubscribe;
  onRemove(fn: (entity: T, id: number) => void): Unsubscribe;
  onChange(fn: (entity: T, id: number) => void): Unsubscribe;
}

interface TownRoomClient {
  readonly selfId: number;
  readonly state: {
    readonly players: EntityMapView<Player>;
    readonly cars: EntityMapView<Car>;
  };
  readonly prediction: { readonly self?: Pick<Player, "x"> };
  send(message: ClientMessage): void;
  input(command: Command): number;
}
```

The descriptor also defines join readiness and the send failure contract. `joinOrCreate` resolves after the initial state is installed and exposes the numeric local player ID as `selfId`. `input` returns the assigned sequence and throws a typed send error when the room is closed or its bounded command queue is full.

```toml
name = "my-game"
tick_rate = 30
wasm_module = ".cyg/current/room.wasm"

[cli]
game = "."
client = "client"
prediction = "auto"
```

```sh
cyg dev
cyg build
cyg-server --config dist/cyg.toml
```

`@cyg/client` owns async initialization, TypeScript types, typed room factory and stable public exports. Keep `cyg-web` as its internal Wasm bridge and `cyg-client` as the source of transport-independent wire, patch and replay behavior. Support bundler and native ESM asset resolution plus explicit runtime asset injection for Node/browser testing. Export one generated TypeScript descriptor per room, with types for join, messages, commands, collections, prediction and schema compatibility. Build the descriptor from a versioned, public schema extracted from the artifact, reusing the existing macro metadata. Join options need an explicit schema derivation for non-unit options. During migration the scratch native code generator remains available for legacy declarations. The generated JS contract carries the runtime room/schema identifiers required to validate incoming state. Project code never imports generated wasm-bindgen glue directly.

Use `engine-config` for the resolved runtime config on both paths. The `--config` loader resolves configured artifact paths against the declaring file. Retain explicit `--wasm` as a documented override during migration; a relative override resolves from the invocation directory, and the override wins with a diagnostic on conflict. An explicitly configured missing or invalid module fails before starting listeners. A config that omits a module can still boot in the supported roomless mode; distinguish field omission from any default path. Detect whether the file opted in to project build settings separately from runtime config. Dev materializes a generated config with paths anchored to its directory and the same resolved values as deploy. It loads a complete artifact set staged in an immutable build directory. After validation, advance the active build atomically; retain the prior successful build on watch failures. Runtime manifests point to exact files by hash. Restart on ABI-incompatible changes in dev and pin existing production rooms to their deployment until drained.

### Roadmap and tradeoffs

1. Test config resolution with differing working directories, explicit overrides, deployments without Cargo, missing files and legacy roomless mode. Patch `src/main.rs` and `engine-config`, then route `cyg dev` child processes through config alone.
2. Extract and version public schema metadata and generate runtime TS plus declarations. Create the package facade over `cyg-web`; exercise transport, lobby, callbacks, prediction and reconnect parity with `cyg_web_parity.test.mjs`, Node and browser tests. Maintain versioned initialization and a compatibility entry during adoption.
3. Migrate README, scaffold and Trash Panda. Deprecate `cyg.js` after feature parity, publish a mapping for old call sites, and remove duplicate runtime implementations in a major release. Keep explicit legacy config fields readable for the published compatibility window.

Publishing a Wasm-backed npm package requires testing asset URLs, MIME types, CSP, SSR and Node loading. Adding a typed facade contributes little per tick if field views stay in the Rust cache and events cross the bridge in batches. Validate package tarballs from clean consumers, including clients served at a subpath.

## 6. Automatic predictor delivery, validation and replay

### Diagnosis and constraints

`cyg-web/src/room.rs` accepts a URL, bytes, compiled module or instance. The URL path fetches, copies through JS/Rust buffers and instantiates. The engine client Wasm is a distinct browser runtime. The authoritative room module compiles on the server. The separate predictor asset is a browser compile in addition to the client runtime compile. Supplying one browser fetch or embedding bytes changes packaging, while the predictor still needs compilation and separate memory. Sharing the authoritative room directly would expose code/data and require resolving engine host imports. Stub imports can change behavior and are unsuitable for a supported predictor.

### Design and syntax

**Before**

```ts
const pred = await raw.predictWasm(entityId, "/trash_panda_predict.wasm", {
  world: captureWorld,
});
```

**After**. The build registers a predictor for `town.players` using the declaration in §4. The room owns its automatic attachment to the authoritative self entity once initial state and the predictor are ready.

```ts
const room = await client.joinOrCreate(town, {});
room.input({ kind: "Move", dx: 1 });
const x = room.prediction.self?.x ?? room.state.players.get(room.selfId)?.x;
```

The build manifest binds room identity, room artifact digest, predictor bytes digest, generated schema/command/ABI hashes, tick settings and prediction-relevant asset identifiers into one deployment ID. Publish the browser-safe subset and announce the required version in join metadata. Default delivery is a same-origin content-addressed asset served by the generated client bundle or CYG's artifact endpoint, immutable and cacheable. Resolve relative URLs against the deployment endpoint and use an explicit distribution policy for CDN deployments. Compile once per digest per page/worker and instantiate independently per prediction session when using the v1/v2 scratch ABI. Bound the module cache and evict failed in-flight promises so retry can succeed. A game may set `prediction = "inline"` to import bytes into an existing JS chunk and avoid a separate HTTP request. Build dev integration provides the matching virtual module or publishes the same manifest and endpoint as production. Keep explicit URLs or byte injection as legacy or advanced APIs.

Validate descriptor and exact version before stepping. For content validation, hash the actual downloaded bytes before activation and instantiate only after ABI/import/export checks. Normal transport trust is HTTPS and the server's join manifest. Await compilation off the initial state critical path. Until activation, send authoritative inputs normally and render server state. On successful activation, seed from the latest coherent authoritative projection and sequence watermark; if replayable history is incomplete, wait for a fresh baseline. Mismatch or load failure exposes a typed status and keeps the session playable. A strict game can require prediction at join. On reconnect, verify the deployment again and reset replay state if schema or epoch changes.

Use one numbered input stream. Record command bytes and immutable world inputs together at command issue. Reconcile when a coherent authoritative snapshot includes the last incorporated command; discard confirmed inputs by wrap-safe sequence arithmetic, seed from authoritative fields, and replay unconfirmed inputs in order. Replay updates render state and suppresses duplicated side effects by command/tick identity. Never treat transport receipt as incorporation. When a required field or world input is missing or stale, stop prediction for that target until the baseline is complete. Use the same explicit step interval on both sides, stable ordering for collision inputs and golden comparisons for numerically sensitive transitions.

### Roadmap and tradeoffs

1. Add manifest types, staged builds and exact-digest handling in `cyg` and the server. Route artifacts from an allowlisted manifest, with strong immutable cache tags and no project filesystem exposure.
2. Add lazy SDK loading, per-digest cache, ABI checks, diagnostics and automatic self binding. Reuse existing numbered-command and world replay plumbing. Avoid per-frame compilation or whole-world repacking when unchanged revisions are available.
3. Add inlining for deployments that require one fewer HTTP request. Verify byte expansion and browser startup time before setting a scaffold default. Exercise stale cached bundles, corrupt bytes, hot rebuild overlap, CSP, absent prediction, lag, packet loss and reconnection.

Default delivery costs one automatic cacheable request on a cold client. Inline delivery saves it and can increase JS payload size and parse cost while invalidating cache across game versions. Multiple room or replay contexts may require separate instances and memories. Sharing one instance becomes viable only with an explicit bounded context ABI and serial execution. Defer link-time fusion of predictor and client runtime until profiling shows it would beat isolated caching enough to justify per-game SDK builds.

## Release sequence and acceptance

| Phase | Scope | Exit criteria |
| --- | --- | --- |
| A | Config resolver, build manifests, baseline measurements | Direct server boot from `dist/cyg.toml`; override and roomless tests; legacy builds and web parity remain green. |
| B | One-package build and single impl | Two isolated outputs from one manifest; no browser imports; current ABI-compatible room and macro fixtures pass. |
| C | Scoped collections and generated TS | Two maps accept identical keys; ordered callbacks and visibility transitions work under reordering; old clients can join legacy rooms. |
| D | Unified entity projection and automatic predictor | Shared source matches legacy goldens; bounded replay with exact integer ABI; compatibility fallback survives stale bundles. |
| E | Trash Panda migration and package adoption | Clean scaffold/build/deploy/browser workflow with no manual Wasm path, adapter ID bands, mirrored motion records or game-managed predictor fetch. |

Before each release, run the current SDK state/view/manual-sync and macro UI suites, guest host integration and config tests in Trash Panda, its simulation fuzz/golden/zero-allocation tests, `cyg` CLI tests, `cyg-client` predictor tests, and web codec, flow, parity, world prediction and browser WebRTC coverage. Add protocol fixtures for malformed v2 packets, snapshot/reset agreement, secrecy and incarnation fences. Run existing suites on the legacy path throughout the compatibility window. Use the migrated game to compare server p50/p99 tick and patch CPU, bytes per client, allocations, predictor replay time, browser startup transfer and compile time, room RSS and cold/warm Rust build time. Establish baselines in Phase A on a pinned workload and hardware, and make any regressions visible at each phase before switching defaults. Roll back by pinning the previous full deployment manifest and retaining both client and server support for the previous protocol during rollout.

This is a specification based on code inspection. Proposed APIs, performance and rollout gates require implementation and verification.
