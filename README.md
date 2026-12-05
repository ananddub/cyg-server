# CYG Server

Authoritative, single-binary multiplayer game server & shared client SDK written in Rust + Core WebAssembly.

## Install

```sh
# prebuilt binaries (cyg + cyg-server) into ~/.local/bin, checksum-verified
curl -fsSL https://raw.githubusercontent.com/ananddub/cyg-server/main/install.sh | sh

# or build from source
cargo install --git https://github.com/ananddub/cyg-server cyg cyg-server
```

Set `CYG_INSTALL_DIR` to install somewhere other than `~/.local/bin`. Windows: download the `.zip` from the latest release.
Note: `cyg new` still needs a cyg-server source checkout (`--sdk-path`), so a binary-only install cannot scaffold yet.

## Quickstart

```sh
# 1. install the CLI (from a checkout of this repo)
cargo install --path crates/cyg

# 2. scaffold a synced room + typed browser client (add `--template predict` for client-side prediction)
cyg new my-game
cd my-game

# 3. run the server, rebuild the wasm and regenerate the typed client on every change
cyg dev

# 4. in a second terminal: the browser client (http://localhost:5173)
cd client && npm install && npm run dev
```

`npm run dev` proxies `/matchmake` and `/ws` to the server `cyg dev` prints (`web_port` in `cyg.toml`, default 3000),
so no env var is needed. Set `VITE_SERVER_URL` only to point the client at a different server.
If `web_port` (3000) or the UDP `port` (8080) is busy, `cyg dev` picks the next free port and prints it; a port you set with a flag or in `cyg.toml` that is busy fails with the PID and command holding it.
The Rust blocks in this file and in `crates/cyg/README.md` are compiled by `cargo test --doc -p engine-sdk`, so they cannot drift from the API.
`scripts/check-templates.sh` (`just check-templates`, run in CI) scaffolds every `cyg new` template into a temp dir and `cyg build`s it, failing when one breaks.
`cyg doctor` prints which `cyg` and `cyg-server` run (path, version, whether they match), the Rust toolchain, Node, the ports `cyg dev` would use and stale generated files, and exits non-zero on a real problem.
`cyg dev` / `cyg build` warn when `cyg.gen.ts` or `game.predict.wasm` is older than the Rust sources they come from.
Every common error (no `cyg.toml`, a typo in `cyg.toml`, missing `cargo` / `npm` / the wasm target, a client opened before `cyg build`) prints what went wrong and the command that fixes it.

`cyg new` writes one Rust crate (`src/lib.rs`), a `cyg.toml` and a Vite client in `client/`. The room is an
`impl` block with hook attributes, and the join options are a struct with `#[derive(CygOptions)]`:

```rust
use engine_sdk::{self as cyg, AutoSync, Client, CygOptions, Deserialize, MapTracker, StateSync};

#[derive(Default, Deserialize, CygOptions)]
#[serde(crate = "engine_sdk::serde")]
pub struct Options { #[serde(default)] pub name: String }   // join options → `{ name?: string }`

#[derive(Default, Clone, PartialEq, StateSync)]
pub struct PlayerSt { pub x: f32, pub z: f32 }

#[derive(Default, AutoSync)]
pub struct MainRoom {
    #[sync]
    players: MapTracker<PlayerSt>,
}

#[cyg::room(max_clients = 16)]
impl MainRoom {
    #[on_join]
    fn joined(&mut self, client: Client, _options: Options) {
        self.players.insert(client.id(), PlayerSt::default());
    }

    #[on_leave]
    fn left(&mut self, client: Client) { self.players.remove(client.id()); }
}
```

Every `#[sync]` field gets its own place in the entity-id space automatically, in field order: the n-th `MapTracker`
owns ids `n * 0x10000 ..` (`insert(client.id(), ..)` is the index inside that block, `map.wire_id(id)` is the wire
id for a `StateView`), and each `StateTracker` takes one id after the last block. Two maps keyed by the same
`client.id()`, or a default `StateTracker` next to a map, never collide. To pick ids yourself use
`MapTracker::new().raw_ids()` / `StateTracker::for_entity(id, ..)`.

`cyg dev` / `cyg build` turn the room's Rust types into `client/src/cyg.gen.ts` (entity types, `room.input.*`,
`room.msg.*`, `room.onMessage`, `connect<Room>Room(url, { options })`), so the browser side is typed end to end:

```ts
import { connectMainRoom } from "./cyg.gen";   // `connect<Room>Room`, named after `ts_room` in `cyg.toml`

const room = await connectMainRoom("http://localhost:3000", { options: { name: "Rocky" } });
room.move(100, 0);   // sugar for `room.sendInput(room.input.Move(100, 0))`: one input frame (needs a `Move(dx, dy)` input variant, else it throws)
room.sendInput(room.input.Move(100, 0));   // the low-level form: `room.input.<Variant>(..)` builds the typed `CygInput` bytes, `sendInput` sends them

// prediction without wiring: set `predict_wasm_url = "/game.predict.wasm"` in cyg.toml (the matchmake response carries it
// as `predictWasm`), then join with `predict: true`; `room.predict.move(dx, dy)` sends one Move frame AND steps the local prediction
const me = await connectMainRoom("http://localhost:3000", { predict: true });
me.predict.move(100, 0);   // sends room.input.Move(100, 0) and steps the prediction with it; the builder runs once
me.predict.raw;            // the `cyg-web` Prediction (view(), fields, …); raw.predictWasm / pred.command keep working underneath
```

The runtime that `cyg.gen.ts` wraps ships as `@cyg/client` (`sdk/client/web`; join, state sync, prediction,
reconciliation, smoothing). See [`crates/cyg/README.md`](crates/cyg/README.md) for `cyg.toml` and the generated
file, and `examples/trash-panda` for a full game. Licensed under [Apache-2.0](LICENSE).

## Four transports, one API

One `connectMainRoom("https://host")` call (the generated `connect<Room>Room`); the room and client code never change.

| Transport | Best for | Browser | Notes |
|---|---|---|---|
| **WebRTC** DataChannels | Browser play, NAT traversal (ICE/STUN/TURN) | Yes | Unordered, DTLS encrypted |
| **QUIC** | Native clients, multiplexed streams | Native | No head-of-line blocking |
| **UDP** | Lowest overhead, bare-metal servers (C-ABI) | Native | 8-byte frame header, ARQ, optional ChaCha20-Poly1305 |
| **WebSocket** | Universal firewall fallback | Yes | Works behind proxies, ordered |

## Workspace Architecture

```text
cyg-server/
├── Cargo.toml                  # Workspace manifest (clang+mold, LTO release profile)
├── src/main.rs                 # Server entrypoint
├── crates/
│   ├── cyg-client/             # Shared client core (.so C-ABI + .wasm): UDP ARQ, schema, prediction, interp
│   ├── cyg-shared-engine/      # Shared deterministic simulation (FixedTimestep, SimStep, InputBuffer, PredictState/PredictInput)
│   ├── cyg-web/                # wasm-bindgen Web SDK generating sdk/client/web/pkg/ (cyg_web.js + .d.ts + .wasm)
│   ├── engine-bus/             # Lock-free inter-thread bus (crossbeam + rtrb SpscChannel)
│   ├── engine-config/          # GameConfig & optional per-room FeaturesConfig
│   ├── engine-constants/       # Zero-dependency shared limits, ABI version, & protocol constants
│   ├── engine-core/            # FixedClock, RoomRng, RateLimiter, RewindManager
│   ├── engine-manager/         # RoomRegistry, seat reservations, lock/capacity, idle reaping
│   ├── engine-nav/             # 2D/3D NavMesh A* pathfinding
│   ├── engine-net/             # mio UDP (recvmmsg/sendmmsg + ARQ), WebRTC (str0m), QUIC, WS
│   ├── engine-physics/         # Rapier 2D & 3D physics (optional per-room)
│   ├── engine-schema/          # Schema descriptors, dirty masks, reliable/unreliable split
│   ├── engine-sdk/             # Rust Core WASM guest SDK (GameRoom, StateView, Private<T>, CygMessage/CygInput)
│   ├── engine-sdk-macros/      # Proc-macros (#[derive(StateSync, AutoSync, CygMessage, CygInput)], #[game_room])
│   ├── engine-server/          # GameHost, pinned sim loop, /matchmake HTTP API, built-in rooms
│   ├── engine-signaling/       # WebRTC signaling hub (SDP/ICE)
│   ├── engine-spatial/         # 2D/3D KD-Tree AOI spatial index (optional per-room)
│   ├── engine-voice/           # 3D spatial proximity Opus voice chat
│   ├── engine-wasm/            # Wasmtime Core WASM runtime, .cwasm AOT cache, epoch watchdog
│   └── engine-webrtc-protocol/ # Zero-copy 8-byte FrameHeader, fragmentation, quantization
└── sdk/
    ├── server/assemblyscript/  # Colyseus-style AssemblyScript SDK (defineRoom, RoomPlugin, Schema, Nav, Rewind)
    ├── client/web/             # Browser SDK: generated pkg/cyg_web.js + cyg_web.d.ts (and legacy cyg.js)
    └── client/csharp/          # Auto-generated C# P/Invoke bindings (NativeMethods.g.cs)
```

## Crate Dependency & Architecture Diagram

```mermaid
flowchart TD
    %% Entrypoint & Host Orchestrator
    MAIN["cyg-server (src/main.rs)"] --> SERVER["engine-server (GameHost, Sim Loop, /matchmake, BuiltinRooms)"]

    %% Server direct dependencies
    SERVER --> NET["engine-net (mio UDP ARQ, WebRTC str0m, QUIC, WS)"]
    SERVER --> MGR["engine-manager (RoomRegistry, SeatTickets, RoomEvents, Threads, Telemetry)"]
    SERVER --> WASM["engine-wasm (Wasmtime Host, .cwasm Cache, Watchdog)"]
    SERVER --> SIG["engine-signaling (WebRTC SDP/ICE HTTP Router)"]
    SERVER --> BUS["engine-bus (Lock-free Bus & SPSC Channels)"]
    SERVER --> CORE["engine-core (FixedClock, RoomRng, RateLimiter, Rewind)"]
    SERVER --> CFG["engine-config (GameConfig & FeaturesConfig)"]
    SERVER --> CONST["engine-constants (Shared Limits & WASM_ABI_VERSION)"]
    SERVER --> PROTO["engine-webrtc-protocol (8B FrameHeader, Fragmentation)"]

    %% Sub-crate dependencies
    NET --> BUS
    NET --> CFG
    NET --> CONST
    NET --> PROTO

    MGR --> BUS
    MGR --> CFG
    MGR --> CONST

    PROTO --> SCHEMA["engine-schema (Schema Descriptors, Dirty Masks)"]

    WASM --> CFG
    WASM --> CONST
    WASM --> CORE
    WASM --> NAV["engine-nav (2D/3D A* Pathfinding)"]
    WASM --> PHYS["engine-physics (Rapier 2D & 3D)"]
    WASM --> SPATIAL["engine-spatial (Kiddo 2D/3D KD-Tree AOI)"]

    PHYS --> CORE
    SPATIAL --> CFG
    VOICE["engine-voice (3D Proximity Opus Voice)"] --> SPATIAL

    %% Guest Room SDKs, Shared Simulation & Client SDKs
    subgraph GUEST["Guest Room Modules (Compiled to .wasm)"]
        AS["sdk/server/assemblyscript/cyg.ts (defineRoom, RoomPlugin, Schema)"]
        RSDK["engine-sdk (GameRoom, StateView, Private, CygMessage, CygInput)"]
        RMAC["engine-sdk-macros (#[game_room(filter_by, sort_by)], derive macros)"]
    end
    RSDK --> CONST
    RSDK --> RMAC
    AS -. "runs inside" .-> WASM
    RSDK -. "runs inside" .-> WASM

    SHARED["cyg-shared-engine (FixedTimestep, SimStep, InputBuffer, PredictState/PredictInput)"]
    SHARED -. "shared sim (optional)" .-> RSDK

    subgraph CLIENT["Client SDKs"]
        CC["cyg-client (.so / .wasm Client Core)"]
        CWEB["cyg-web (wasm-bindgen Web SDK)"]
        WEB["sdk/client/web/pkg (cyg_web.js + cyg_web.d.ts) & legacy cyg.js"]
        CS["sdk/client/csharp (NativeMethods.g.cs)"]
    end
    CWEB --> CC
    WEB --> CWEB
    WEB -. "predictWasm (optional)" .-> SHARED
    CS --> CC
    CC -. "UDP / WebRTC / QUIC / WS + /matchmake" .-> SERVER
```

### What Each Crate Does

| Crate | Role | Key Dependencies |
|---|---|---|
| **`engine-server`** | Main server host, pinned sim loop, HTTP `/matchmake` (`joinOrCreate`, `create`, `join`, `consume/{token}`, `rooms`, `lobby/events`), native `Relay`/`Queue`/`Lobby` | `engine-net`, `engine-manager`, `engine-wasm`, `engine-signaling`, `engine-bus`, `engine-core`, `engine-config`, `engine-webrtc-protocol` |
| **`engine-manager`** | Concurrent `RoomRegistry` (`scc::HashMap`), `SeatTicket` TTLs, `RoomEvent` listener stream, idle reaping, `ThreadSupervisor`, `TickTelemetry` | `engine-bus`, `engine-config` |
| **`engine-net`** | Multi-transport networking: `mio` UDP (`recvmmsg`/`sendmmsg` + ARQ), `str0m` WebRTC DataChannels, `quinn-proto` QUIC, WebSocket fallback | `engine-bus`, `engine-config`, `engine-webrtc-protocol` |
| **`engine-wasm`** | Wasmtime sandboxed Core WASM runtime, `.cwasm` AOT cache, epoch watchdog, feature-gated host ABI bindings | `engine-config`, `engine-core`, `engine-nav`, `engine-physics`, `engine-spatial` |
| **`engine-bus`** | Lock-free inter-thread message bus (`crossbeam` + `rtrb` SPSC queues) | `engine-constants` |
| **`engine-constants`** | Zero-dependency shared limits, buffer caps, timeouts, and `WASM_ABI_VERSION` | None |
| **`engine-core`** | `FixedClock`, deterministic `RoomRng`, `RateLimiter`, `RewindManager` (RTT lag compensation) | `engine-constants` |
| **`engine-config`** | `GameConfig`, `LifecycleConfig`, and per-room `FeaturesConfig` (`spatial_2d`, `physics_2d`, `nav_2d`, `rewind`, etc.) | None |
| **`engine-schema`** | Field descriptors (`t.number`, `t.int32`, `t.string`, `t.array`, `t.map`), dirty masks, reliable/unreliable split | None |
| **`engine-webrtc-protocol`** | Zero-copy 8-byte `FrameHeader`, packet fragmentation, quantization | `engine-schema` |
| **`engine-spatial`** | 2D & 3D KD-Tree (`kiddo`) Area-of-Interest spatial index | `engine-config` |
| **`engine-physics`** | Rapier 2D & 3D rigid-body/collider simulation | `engine-core` |
| **`engine-nav`** | 2D grid & 2D/3D NavMesh A* pathfinding (`NavGrid2D`, `NavMesh2D`, `NavMesh3D`) | None |
| **`engine-voice`** | 3D spatial proximity Opus voice routing | `engine-spatial` |
| **`engine-signaling`** | HTTP WebRTC SDP/ICE signaling router | None |
| **`engine-sdk`** | Rust guest WASM SDK (`GameRoom`, `StateView`, `Private<T>`, `CygMessage`, `CygInput`, `PluginSet`, `RelayRoom`, `QueueRoom`, `LobbyRoom`) | `engine-constants`, `engine-sdk-macros`, `glam`, `postcard`, `serde` |
| **`engine-sdk-macros`** | Proc-macros for `#[derive(StateSync, AutoSync, CygMessage, CygInput)]` and `#[game_room(filter_by, sort_by, max_clients)]` | `venial`, `quote` |
| **`cyg-client`** | Shared client core (`.so` C-ABI + `.wasm`): UDP ARQ, schema decode, join/reconnect session, matchmaking addresses, prediction, interpolation | None (client-side) |
| **`cyg-web`** | `wasm-bindgen` Web SDK generating `sdk/client/web/pkg/{cyg_web.js, cyg_web.d.ts, cyg_web_bg.wasm}` | `cyg-client`, `wasm-bindgen`, `web-sys` |
| **`cyg-shared-engine`** | Shared deterministic simulation (`FixedTimestep`, `SimStep`, `InputBuffer`, `reconcile`, `Body2D`/`Body3D`, `PredictState`/`PredictInput`) | `glam`, `bytemuck`, `postcard`, `serde` |

## How It Works (End-to-End Request & Tick Flow)

```mermaid
sequenceDiagram
    participant C as Client (Web / C# / Native)
    participant HTTP as engine-server (/matchmake + Signaling)
    participant MGR as engine-manager (RoomRegistry)
    participant NET as engine-net (UDP / WebRTC / QUIC / WS)
    participant SIM as engine-server (Pinned Sim Thread)
    participant WASM as engine-wasm (Wasmtime Room)

    C->>HTTP: POST /matchmake/joinOrCreate/arena_1
    HTTP->>MGR: create_room (if needed) + reserve_seat_ticket (15s TTL)
    MGR-->>HTTP: SeatTicket (seatToken, expiresMs)
    HTTP-->>C: { room, wsPort, seatToken, expiresMs }

    C->>HTTP: POST /matchmake/consume/{seatToken} (or transport connect)
    HTTP->>MGR: consume_seat_ticket -> join_peer()
    MGR-->>HTTP: RoomEvent::Updated -> /matchmake/lobby/events

    C->>NET: Connect + send inputs (UDP / WebRTC / QUIC / WS)
    NET->>SIM: Push inbound packets via engine-bus
    SIM->>WASM: on_create() -> on_join(id) -> on_input(id, bytes) -> on_tick(tick, dt)
    WASM-->>SIM: Outbound deltas (reliable state/msgs + unreliable transforms)
    SIM->>NET: Push outbound frames via engine-bus
    NET-->>C: Deliver deltas (ARQ reliable or raw unreliable)
```

### WASM ABI Handshake & In-Band Schema Sync Flow

```mermaid
sequenceDiagram
    participant SDK as engine-sdk (Guest WASM)
    participant HOST as engine-wasm (HostState)
    participant SIM as engine-server (Sim Loop)
    participant CLI as cyg-client (Decoder)

    SDK->>HOST: on_create() -> host_abi_version()
    HOST-->>SDK: WASM_ABI_VERSION (1)
    Note over SDK,HOST: Panics cleanly on ABI mismatch

    SDK->>SDK: field_id(name, kind) -> FNV-1a u8 + linear probe
    SDK->>HOST: host_register_schema("id:kind:name,...")
    HOST->>HOST: Update schema_descriptor & set schema_dirty = true

    SIM->>HOST: on_tick(tick, dt)
    SIM->>HOST: take_schema_update()
    HOST-->>SIM: Some(desc) when schema changed mid-match
    SIM-->>CLI: Reliable [tag::SCHEMA | desc] before tick deltas
    CLI->>CLI: apply_schema_descriptor(desc)
```

---

## Step-by-Step: How to Work With CYG Server

### 1. Run the Server

```bash
# Run with defaults
cargo run --release

# Or override ports, tick rate, config, and default WASM room bundle
cargo run --release -- \
  --config config.toml \
  --port 7777 \
  --web-port 8080 \
  --tick-rate 60 \
  --wasm sdk/server/assemblyscript/build/game.wasm \
  --log-level info
```

> **WebRTC behind NAT (cloud VMs, Azure, Docker, reverse proxies)**: when the server's public IP is not on a local NIC (e.g. public `172.198.56.113` mapped to private `172.16.0.4`), announce it in ICE host candidates with `--public-ip 172.198.56.113` or `[control] public_ip = "172.198.56.113"` (the flag wins). The answer then carries both the local and the public candidate on the UDP port; unset keeps local-only behaviour. The UDP port must be forwarded/opened to the host.

> **Optional Subsystems (`FeaturesConfig`)**: Expensive host subsystems (`spatial_2d`, `spatial_3d`, `physics_2d`, `physics_3d`, `nav_2d`, `rewind`) are **disabled (`false`) by default** so rooms pay zero memory/CPU cost unless enabled in `GameConfig.features`.

> **Lag compensation** needs `[features] rewind = true`. The room records positions every tick (`this.ctx.rewind.record`) and asks what a shooter's ray hit (`this.ctx.rewind.raycast`, see Shooting under Client SDKs) or where a target was for them (`this.ctx.rewind.sampleForClient`). The server goes back by the shooter's round trip plus their view delay:
>
> ```toml
> [netcode.rollback]
> history_ticks = 64      # about 1 s at 60 Hz, 0.5 s at 128 Hz
> interpolation_ms = 0    # view delay of clients that do not report one
> max_view_delay_ms = 200 # largest delay believed from a client; 0 ignores reports
> max_rewind_ms = 500     # never rewind further; lower it for competitive games
> ```
>
> A client that interpolates reports its view delay; a room can override it with `client.viewDelay = ms` (Rust: `ctx.set_view_delay`). The round trip (`client.rtt`) is the lowest of the last 8 samples, taken about once a second: WebSocket from ping replies, raw UDP from acknowledgements, QUIC from the QUIC stack and WebRTC from ICE checks. So a late reply now and then, or waiting for the client's next frame, hardly counts, and a link that became slower takes a few seconds to show. A client that delays every reply is still rewound further, up to `max_rewind_ms`; a server cannot tell that from a slow link.

---

### 2. Write Game Rooms in AssemblyScript (`sdk/server/assemblyscript/`)

1. Define one or more rooms and plugins in TypeScript/AssemblyScript using [cyg.ts](sdk/server/assemblyscript/cyg.ts):

```ts
import {
  Client,
  defineRoom,
  LobbyRoom,
  QueueRoom,
  Reader,
  RelayRoom,
  Room,
  RoomPlugin,
} from "./cyg";

// Reusable plugin (hooks: onCreate, onJoin, onTick, onMessage, onLeave, onDispose)
class AntiSpamPlugin extends RoomPlugin {
  onMessage(_room: Room, _client: Client, type: string, _msg: Reader): bool {
    return type == "spam"; // true consumes message before room handlers run
  }
}

class ArenaRoom extends Room {
  onCreate(): void {
    this.setMaxClients(8);
    this.use(new AntiSpamPlugin());

    // Timers (Colyseus-style RoomClock)
    this.clock.setInterval((r: Room): void => {
      r.broadcast("heartbeat", r.clock.elapsedMs.toString());
    }, 5000);

    // Named message handler
    this.onMessage("ping", (_client: Client, _msg: Reader, r: Room): void => {
      r.broadcast("pong", "ok");
    });
  }

  onJoin(client: Client): void {
    this.ctx.spatial.upsert(client, 0, 0);
    this.broadcast("chat", `${client.sessionId} joined.`);
  }

  onTick(_tick: i32, dt: f32): void {
    this.ctx.physics.step(dt);
  }

  onDrop(client: Client): void {
    this.allowReconnection(client, 15); // hold seat for 15s
  }
}

// Register multiple room types in a single .wasm bundle
defineRoom("arena", (): Room => new ArenaRoom());
defineRoom("relay", (): Room => new RelayRoom());
defineRoom("queue", (): Room => new QueueRoom());
defineRoom("lobby", (): Room => new LobbyRoom());
```

2. Compile to Core WASM:

```bash
cd sdk/server/assemblyscript
npm install

# With @schema transform (for example.ts):
npx asc example.ts --outFile build/example.wasm --runtime incremental --optimize --transform ./transform.mjs

# Or without transform (re-export entrypoints from cyg.ts):
# export { alloc, on_command, on_create, on_dispose, on_drop, on_input, on_join, on_leave, on_reconnect, on_tick } from "./cyg";
npx asc game.ts --outFile build/game.wasm --runtime incremental --optimize
```

Use the `incremental` runtime. `stub` never frees memory, so a room using it runs out of memory under input traffic.

3. For state-synced fields with `@schema` (`Schema`, `MapSchema`, `ArraySchema`, `t.string`, `t.array`, `.unreliable()`), see [example.ts](sdk/server/assemblyscript/example.ts).

---

### 3. Write Game Rooms in Rust (`engine-sdk`)

Write authoritative Core WASM rooms (`wasm32-unknown-unknown`) with Colyseus-style `#[cyg::room]` hook attributes, `#[derive(StateSync, AutoSync)]`, `StateView`, `Private<T>`, `CygMessage`, and `CygInput`:

```rust
use engine_sdk::{
    self as cyg, AutoSync, Client, CygInput, CygMessage, CygOptions, Deserialize, MapTracker,
    Private, RoomContext, StateSync, StateView,
};

#[derive(Default, Deserialize, CygOptions)]
#[serde(crate = "engine_sdk::serde")]
struct JoinOpts { #[serde(default)] name: String }

// `default = "unreliable"` makes every field unreliable unless marked `#[sync(reliable)]`
// (omit it and fields are reliable unless marked `#[sync(unreliable)]`): mark the minority.
#[derive(StateSync, Default, Clone, PartialEq)]
#[sync(default = "unreliable")]
struct Player {
    x: f32,
    y: f32,
    #[sync(reliable)]
    hp: i32,
    #[sync(reliable)]
    name: String,
    #[sync(view)]
    secret_role: String,     // only sent to clients granted via StateView
    secret_hand: Private<i32>, // only sent to owning client
}

#[derive(CygMessage)]
enum ServerEvent {
    Moved { id: i32, x: f32 },
}

#[derive(CygInput)]
enum PlayerInput {
    Move { dx: f32, dy: f32 },
}

#[derive(CygMessage)]
enum ClientMsg {
    Taunt,
    Spectate { target: i32 },
}

#[derive(AutoSync, Default)]
struct ArenaRoom {
    #[sync]
    players: MapTracker<Player>,
    #[view]
    view: StateView,
}

// `input` / `msg` / `options` are inferred from the `#[on_step]` / `#[on_message]` / `#[on_join]` signatures
// (explicit `input = ..`, `msg = ..`, `options = ..` still override). The server enum is announced lazily:
// the first `client.send(&ServerEvent)` / `broadcast_bin` sends `__server_schema` first, and again after a
// reconnect, so `server_msg = ..` is optional.
#[cyg::room(filter_by = ["map"], sort_by = ["clients:desc"], max_clients = 4)]
impl ArenaRoom {
    #[on_create]
    fn create(&mut self, ctx: &RoomContext) { // `&RoomContext` is optional: take it only when you use it
        ctx.set_metadata(r#"{"map":"desert"}"#);
    }

    #[on_join]
    fn joined(&mut self, client: Client, options: JoinOpts) {
        let mut p = Player { hp: 100, name: options.name, ..Default::default() };
        p.secret_hand = Private::new(client, 7);
        self.view.allow(client, client.id());
        self.players.insert(client.id(), p);
    }

    /// Typed client message: already decoded, no byte slicing.
    #[on_message]
    fn message(&mut self, ctx: &RoomContext, client: Client, msg: ClientMsg) {
        match msg {
            ClientMsg::Taunt => ctx.emit(&ServerEvent::Moved { id: client.id(), x: 0.0 }),
            ClientMsg::Spectate { .. } => {}
        }
    }

    /// The player step: the macro decodes each input frame via `CygInput` (`input = PlayerInput`) and hands over
    /// the typed value: no raw bytes, no manual frames. `number` is always a real `u32`: the SDK resolves frames that
    /// arrive without a command number to the client's last number + 1 (forgotten on leave/drop), so there is no sentinel to check.
    #[on_step]
    fn step(&mut self, ctx: &RoomContext, client: Client, seq: u32, input: &PlayerInput) {
        let PlayerInput::Move { dx, .. } = *input else { return };
        if let Some(p) = self.players.get_mut(client.id()) {
            p.x += dx;
            ctx.emit(&ServerEvent::Moved { id: client.id(), x: p.x });
        }
    }

    #[on_tick]
    fn tick(&mut self) { /* fixed-step simulation (`dt: f32` / `tick: i32` optional) */ }
}
```

> `#[derive(CygMessage)]` / `#[derive(CygInput)]` enums are byte-synced as `[variant_u8][fields_LE]` (fields little-endian, `Vec<T>` as a `u16` count then elements), so Rust and the generated TypeScript agree without a hand-written codec. `#[game_room]` on `impl GameRoom for ...` still works; `#[cyg::room]` (an alias of `engine_sdk::room`) is the inherent-impl form with per-hook attributes (`#[on_create]`, `#[on_join]`, `#[on_leave]`, `#[on_message]`, `#[on_step]`, `#[on_tick]`, `#[on_drop]`, `#[on_reconnect]`, ...). Hook parameters are classified by shape and may be dropped when unused: `&RoomContext` everywhere, `tick: i32` / `dt: f32` on `#[on_tick]` and the pure `#[on_step]`, `consented: bool` on `#[on_leave]` (the order stays; `Client`, `number: u32` of a typed `#[on_step]`, and payload params are required). Anything else is a `compile_error!` naming the expected signature.

- **Code-defined matchmaking (`#[game_room]`):** `filter_by`, `sort_by`, and `max_clients` are exported directly from the WASM module and merged by `engine-server` without duplicating them in `config.toml` (`config.toml` remains an optional override).
- **Runtime room controls (`RoomContext`):** `ctx.set_metadata(...)`, `ctx.set_metadata_typed(&val)`, `ctx.set_private(bool)`, `ctx.set_unlisted(bool)`, `ctx.lock()`, `ctx.unlock()`, `ctx.set_max_clients(n)`.
- **TypeScript codegen:** `engine_sdk::write_dts::<ServerEvent, PlayerInput>(path)` generates `.d.ts` definitions for client events and inputs. `cyg build` / `cyg dev` go further: with `[cli] ts_out = "client/src/net/cyg.gen.ts"` in `cyg.toml` they emit a whole typed client from the compiled room's schemas: entity interfaces and wire→client field tables, the `ServerMsg` union with `room.onMessage(tag, handler)` (fed by `ctx.emit` / `ctx.broadcast` as well as the binary `send_bin` / `broadcast_bin`), typed `room.input.<Variant>(…)` / `room.msg.<Variant>(…)`, the decoded `GameState` / `EntityOf<K>` / `StateHooks` (typed `onAdd` / `onChange` / `onRemove` / `listen`), the join options interface (`#[derive(CygOptions)]` → `TownOptions`), a `SCHEMA_HASH` handshake (a stale generated client fails on join with "Schema mismatch — run cyg build"), and `connect<Room>Room(url, opts)`. The raw `cyg-web` room stays private to the generated wrapper (`rawRoom()` is the engine's escape hatch). `PoseSmoother` / `Predict.value` / `Reconciler.display` are typed by the entity's fields, so `"yaww"` does not compile. See [`crates/cyg/README.md`](crates/cyg/README.md).

---

### 4. Built-in Native Rooms (No WASM Required)

Even without loading any `.wasm` file, `engine-server` provides three rooms by type ([rooms.rs](crates/engine-server/src/rooms.rs)):
- **`relay`**: Forwards inputs/messages between connected peers.
- **`queue`**: Groups waiting players, creates a room for each group and sends every member a `match_ready` message with a seat reservation (`roomId`, `roomType`, `wsPath`, `seatToken`).
- **`lobby`**: Sends the public room list (`rooms`), then `+` (a listing) and `-` (a room id) as rooms change.

```toml
[rooms.queue]
max_clients = 2                 # group size

[rooms.queue.options]
match_room = "game"             # room type to create
max_wait_ticks = 1280           # then start with whoever is waiting
```

---

### 5. Rooms and Matchmaking

A **room type** (`game`) has any number of **room instances** (`game`, `game.1f3a9c04`, ...). Settings per type:

```toml
[rooms.game]
max_clients = 4
filter_by = ["mode"]            # join requests only match rooms with the same value
sort_by = ["clients:desc"]      # or "<metadata key>:asc"; oldest first by default

[rooms.game.options]            # override whatever the client asks for
ranked = true
```

| Method & Path | Purpose |
|---|---|
| `POST /matchmake/joinOrCreate/{type}` | Seat in a matching room, creating one if none has space |
| `POST /matchmake/create/{type}` | Always create a new room |
| `POST /matchmake/join/{type}` | Existing matching room only (`404` if none) |
| `POST /matchmake/joinById/{roomId}` | A specific room, including private ones (`404` / `409`) |
| `POST /matchmake/consume/{token}` | Spend a seat ticket without connecting (do not also connect with it) |
| `GET /matchmake/rooms?type={type}` | Public rooms: `id`, `variant` (type), `clients`, `maxClients`, `locked`, `metadata` |
| `GET /matchmake/lobby/events?since={seq}` | Long-poll (25s) for `created` / `updated` / `removed` events |
| `GET /metrics` | Room, client and tick latency metrics (Prometheus text) |

The body of a matchmake request is a JSON object of **join options** (at most 4 KiB). The response is `{ roomId, roomType, wsPort, udpPort, wsPath, seatToken, udpCredential, expiresMs }`.

Names are 1-64 characters of `A-Z a-z 0-9 _ . : -`. Room creation is rate limited by `control.rate_limit_rps` and `control.rate_limit_burst` (`429`). Browser origins are set with `control.cors_origins` (default `["*"]`).

In a room: `roomType`, `option(key)`, `setMetadata(json)`, `setPrivate()` (joinable by id only), `setUnlisted()` (matched but not listed). A room is public until its `onCreate` has run, so its id may appear once in lobby events.

### Seat tickets

A seat token places a client in the matched room:

- **WebSocket**: connect to `ws://host:{wsPort}{wsPath}?seatToken={token}`.
- **UDP, QUIC, WebRTC**: send a `Join` frame (opcode 8, reliable, body = token) first. `cyg-client` does this with `cyg_client_join`.

**Native clients over UDP** connect to `{server host}:{udpPort}` with `ClientState::join_udp` (C: `cyg_client_join_udp`) and call `poll_net` (`cyg_client_poll`) every frame. The client pings every second, treats 5 s of silence as a lost connection, resumes the seat from a new socket and reports `Joined`, `Dropped`, `Reconnected`, `AttemptFailed` and `Left` events. Reliable inputs sent meanwhile are delivered afterwards; unreliable ones are discarded.

**Native clients over WebSocket** pass the seat address with its token (`ws://{host}:{wsPort}{wsPath}?seatToken={token}`, as `matchmake::seat_url` builds it) to `ClientState::join_ws` (C: `cyg_client_join_ws`), then poll and receive events in the same way. Connecting happens in the background. `wss://` works too (see Securing a public server). These are the `ws` and `tls` Cargo features of `cyg-client`, on by default.

The server drops a peer after 30 s of silence. It pings every WebSocket peer once a second, so an idle but reachable client stays seated, and the pongs measure its round trip. A peer that sends automatic heartbeats (a ping with nonce `0xFFFFFFFF`, as the native client does) is dropped after 10 s.

UDP has no connection to close, so the server says why it drops a peer: a `Leave` frame carrying a close code (`4001` removed, `1008` join refused, `1001` idle or shutting down, `1011` undeliverable). Because the server first has to notice the silence, resuming can take 10-15 s after a loss. A connection made with `join_udp` is not encrypted: the seat token can be read, and a close notice forged, by anyone on the path. Use `join_udp_secure` on public networks.

By default a ticket is **optional**, so anyone can join. Set `require_seat_ticket = true` (or `CYG_REQUIRE_SEAT_TICKET=true`) to refuse peers without one. Use it on any public server: without it, spoofed UDP addresses can fill rooms.

Over raw UDP, reliable messages reach the room in the order they were sent: a later one waits for a lost earlier one (head-of-line blocking), so send what may be skipped unreliably. A client of your own must number its reliable frames without gaps. QUIC and unordered WebRTC channels do not guarantee order.

A room that calls `allowReconnection` in `onDrop` holds the seat; the player resumes it by connecting again with the same token. A deliberate leave (WebSocket close code 4000, or a `Leave` frame) frees the seat at once. The browser `cyg-web` room reacts to `pagehide` / `pageshow`: a closed or navigated-away tab (and any page on WebRTC, which a browser never restores; Chrome still reports it as `persisted`) sends the consented leave, so its seat is freed at once, and the server also ends a WebRTC peer as soon as its data channel closes instead of after the 30 s idle timeout. A page entering the back/forward cache over the WebSocket closes its link as a drop at once: the room's own policy then applies, a room that calls `allowReconnection(n)` in `onDrop` keeps the seat for `n` seconds and a restored page (`pageshow` with `persisted`) resumes it (`onDrop`, then `onReconnect`), while a room without it frees the seat immediately; a page restored after the window fails to resume and reports `onLeave(4003)` after the reconnect retries.

---

### 6. Authentication

```toml
[auth]
jwt_secret = "at-least-16-characters-shared-with-your-login-service"
required = true                 # refuse matchmaking without a token; implies seat tickets
```

Clients send `Authorization: Bearer <HS256 JWT>` to `/matchmake` (`client.auth.token` in the web SDK). The server checks the signature and `exp` (required) and `nbf`. The room then decides:

```ts
onAuth(client: Client): bool {
  return client.auth("sub") != "" && client.option("mode") != "banned";
}
```

Returning `false` frees the seat and closes the connection. Without a ticket there are no claims and no options. The CYG server does not issue tokens or store users.

#### Securing a public server

```toml
require_seat_ticket = true      # only matchmade players
require_udp_encryption = true   # ignore plain raw UDP

[tls]
cert_file = "/etc/cyg/fullchain.pem"
key_file = "/etc/cyg/privkey.pem"

[limits]
connections_per_ip = 64              # game connections, and signaling sockets; 0 = off
matchmake_per_ip_per_second = 20     # 0 = off
matchmake_burst_per_ip = 40
exempt_loopback = true
```

**TLS.** With `[tls]` set, the HTTP API, signaling and game WebSockets answer only as `https://` and `wss://`. The web SDK needs no change beyond an `https://` address. Native clients accept certificates of public authorities; for a private or self-signed one call `trust_certificate(pem)` (C: `cyg_client_trust_certificate`) before joining. The certificate is read at start, so restart to renew it. QUIC still uses a throwaway self-signed certificate. Without `[tls]`, put a TLS proxy in front of both the HTTP and the WebSocket port.

**Encrypted UDP.** Each seat reservation (and queue `match_ready`) carries a `udpCredential`. Pass it to `ClientState::join_udp_secure` (C: `cyg_client_join_udp_secure`) in place of the seat token; events and reconnection work as with `join_udp`. Every datagram is then encrypted and authenticated (ChaCha20-Poly1305, new keys per connection, replays refused), including the server's close notices. The credential is a secret: it is only safe if matchmaking was fetched over HTTPS. A server restart invalidates credentials. A client that changes address (switching networks) reconnects. The protocol is this project's own and has not had an independent security review ([secure.rs](crates/engine-webrtc-protocol/src/secure.rs)).

**Signaling.** When seat tickets or authentication are required, `/ws/{room}/{peerId}` needs `?token=`: a seat token for the room of that name, or a valid JWT.

**Limits.** Counted per IPv4 address or IPv6 /64. Players behind one router or carrier NAT share an address, so raise the numbers if that is normal for you. Clients on this machine are exempt by default; behind a reverse proxy every client has the proxy's address, so limit them at the proxy (and set the limits to `0` if the proxy is on another machine). These limits do not stop floods of packets from many or forged addresses; that needs protection in front of the server.

---

### 7. Synced State

```ts
const Card = schema({ value: t.int32() });
const Player = schema({
  name: t.string(),
  hand: t.array(Card).view(),   // only for clients whose view contains this player
  tags: t.map(t.string()),
});
const State = schema({ players: t.map(Player), turn: t.int32() });

class GameRoom extends Room {
  state: State = new State();
  onJoin(client: Client): void {
    const player = new Player();
    this.state.players.set(client.sessionId, player);
    client.view.add(player);
  }
}
```

- Field types: numbers (`i32` / `f32`), `bool`, `string`, nested schemas, `t.map(...)`, `t.array(...)`.
- Arrays: `push`, `pop`, `removeAt`, `clear`, `[]`. Maps: `set`, `get`, `delete`, `clear`.
- Each object has one parent. Removing it from its parent removes it from clients.
- Fill a private object in the same tick in which you attach it; values set on a detached object in an earlier tick have already been broadcast.
- Late and reconnecting players receive the state they are allowed to see.

---

### 8. Database Webhook

Rooms store and load data through **your** backend:

```toml
[webhook]
url = "https://api.example.com/cyg"
secret = "at-least-16-characters"
timeout_ms = 5000
```

```ts
this.save("score:" + client.sessionId, "42");
this.load("config", (room: Room, status: i32, body: string): void => { /* ... */ });
this.request("match_result", `{"winner":${jsonString(client.sessionId)}}`);
```

Each request is a `POST` of `{ event, room, roomType, requestId, data }` with headers `x-cyg-timestamp` and `x-cyg-signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + body)>`. Verify the signature and reject old timestamps. `status` is `0` when no response arrived. Requests are not retried; a room may have 32 in progress. Requests made in `onDispose` are sent during shutdown, but their replies are not delivered. In Rust use `ctx.webhook(...)` and `on_webhook`.

---

### 9. Client SDKs

```js
import { Client } from "./cyg.js";

const client = new Client("http://localhost:3000");
client.auth.token = jwtFromYourLogin;
const room = await client.joinOrCreate("game", { mode: "ranked" });

room.state.players.onAdd((player, sessionId) => {
  player.listen("name", (name) => console.log(sessionId, name));
});
room.onDrop(() => console.log("reconnecting..."));
room.onReconnect(() => console.log("back"));
room.ping((ms) => console.log(ms));
room.send("turn");
room.leave();
```

The client core reports only what changed (`cyg_client_track_changes`, `cyg_client_take_changes`; format in [changes.rs](crates/cyg-client/src/changes.rs)), so applying an update costs as much as the update, not the whole state.

**Server time.** Every synced state payload ends with the server tick and clock it is from, and the core estimates the server clock from pings that the server answers with its time ([clock.rs](crates/cyg-client/src/clock.rs)). In the web SDK read `room.serverTime`, `room.clockRoundTrip` and `room.stateTime` (`{ tick, serverTime }`), all in milliseconds; `room.serverTime - room.stateTime.serverTime` is the age of the newest state. The native transports do the same inside `poll_net` (`server_time_now`, C: `cyg_client_server_time_now`, `cyg_client_state_time`); an SDK with its own transport calls `cyg_client_set_time` before feeding packets and sends the frames of `cyg_client_clock_ping`. The clock counts from server start, is sampled in a short burst after joining and then every 2 s, never runs backwards for small corrections, and is off by half of any difference between the two directions of the link. A quiet room sends no state, so `stateTime` stands still. The host closes every `TAG_STATE` frame a Rust guest sends (`sync*`, `sync_to`, `AutoSync`, per-client views) with the tick and time, so `onTimedState((serverMs, inputSeq, payload) => ...)` fires for each stamped frame (`inputSeq` = last acknowledged command, `0` if none) and interpolation uses the server's own timestamps. A room whose `sync*` bytes are not an op-stream (opaque `sync_typed` payloads) calls `ctx.net().set_state_stamp(false)` to send them untouched. Ping nonces `0xC1000000`-`0xC1FFFFFF` are reserved for the clock.

For WASM rooms, `ctx.clock_ms()` reads the server's monotonic clock in milliseconds from `on_create` onward. Rooms created later share the same time origin as client clock estimates and state timestamps.

**Interpolation.** Ask for the numbers to smooth once, then sample them every frame:

```js
room.interpolate({ x: true, y: true, angle: { angle: "degrees" } }, { delay: 100, extrapolate: 100 });
// each frame
const time = room.renderTime;
for (const player of room.state.players.values()) {
  draw(room.sample(player, "x", time), room.sample(player, "y", time), room.sample(player, "angle", time));
}
```

`renderTime` (like `serverTime`) runs on a monotonic sub-millisecond local clock (`performance.now()`, exposed as `nowMs()` in `cyg-web`), so it advances smoothly at any frame rate. It is the server time of the newest state that should have arrived, less `delay`. A value is blended between the two updates around that time, in a straight line, or with `{ curved: true }` along a curve that stays between them (C: `cyg_client_set_interpolation_curve`). A field the server left out of newer state is at rest; one whose update is merely late carries on for up to `extrapolate` ms and then returns. `snap` shows a jump larger than it at once. The state itself (`player.x`) stays exact. Only numeric schema fields are smoothed, not numbers held directly in a map or array, or custom timed payloads. Smooth remote objects; the player's own character belongs to prediction. The client reports `delay` to the server, which adds it to that player's lag compensation. Native: `interpolate`, `set_interpolation`, `render_time_now`, `sample_f32` (C: `cyg_client_interpolate`, `cyg_client_sample`, ...).

**Player commands.** For movement and shooting, send numbered commands, one per client tick at the server's tick rate (`tick_rate`, 60 by default), also while the player does nothing:

```js
// client, 60 times a second
room.sendCommand(new Uint8Array([buttons, aim]));   // at most 128 bytes
room.onCommandAck((number, tick) => {});            // reflected in the state you have
```

```ts
// room: runs before onTick; move the player by one tick's worth
onCommand(client: Client, command: Reader, number: u32): void {
  this.state.players.get(client.sessionId).x += <f32>command.bytes()[0] / 60.0;
}
```

Each frame repeats up to 6 unacknowledged commands, so losing 5 frames in a row costs nothing. The server queues each player's commands (a 32-command jitter buffer), runs them in order and once each (a number that arrives late is waited for up to 3 ticks instead of being skipped), normally one a tick and up to 4 to catch up; over time a player never runs more than one a tick, however fast they send, so excess commands are dropped. After the state of a tick it tells the player the last number processed; `room.pendingCommands` are those the prediction's server values do not include yet (unacknowledged, or acknowledged but the state of their tick has not arrived). Inside `onCommand`, lag compensation also goes back over the time the command waited in the queue. `sendCommand` returns `undefined` while reconnecting. If no later command goes out to repeat them, unanswered commands are sent again after 100 ms or 1.25 round trips (C hosts with their own transport: `cyg_client_resend_commands`). `room.tickRate` is the server's rate, once seated (native: `tick_rate`). Rust rooms implement `on_command` (default: `on_input`). Native: `send_command_net` (C: `cyg_client_send_command`). Keep fields used for prediction reliable (the default). Command frames have their own limit of `2 × tick_rate + 60` a second, outside `max_messages_per_second`.

**Prediction.** Give the room's movement rule to the client, so the player's own entity moves at once:

```js
const me = room.state.players.get(room.sessionId);
const self = room.predict(me, { x: { snap: 100 }, y: { snap: 100 } }, (state, command) => {
  state.x += command[0] / 60;          // the same as onCommand in the room
}, { smoothing: 12 });

// each client tick
self.command(new Uint8Array([buttons, aim]));   // instead of room.sendCommand
// each frame
const { x, y } = self.view();                   // self.state is the exact value
```

The acknowledgement `(number, tick)` names the tick whose state includes the commands up to `number`, so the client takes the predicted fields from exactly that tick's state (recorded when its frame arrives, whatever order ack and state arrive in) and applies the later commands again. A state frame is never applied over a newer tick's value of the same field (late or reordered unreliable frames are dropped per field), and when the frame of an acknowledged tick is lost the commands simply stay in the replay until a later tick answers, so jitter and loss cannot step the prediction back. A tick whose frame never comes (a player standing still or against a wall changes nothing, so no frame is sent) is answered after max(100 ms, 1.5 round trips) by the newest state before it. Unstamped state (`set_state_stamp(false)`) has no ticks to match: the state at hand is taken at the acknowledgement. The client eases in any difference and eases in any difference at `smoothing` per second (a difference above `snap` shows at once). `step` must depend only on the listed fields and the command, as the room does: anything else that affects movement (velocity, a jump timer) has to be a synced field in the list, and the fields must be reliable (the default). Up to 32 numbers of one entity. The view changes once per client tick; at higher frame rates pass `betweenTicks: true` to draw the way from the last prediction to the new one, up to a tick later (native: `prediction_view_between`). Native Rust: `predict`, `send_predicted_command_net`, `predicted_view`; C: `cyg_client_predict` and the replay steps described in [ffi/predict.rs](crates/cyg-client/src/ffi/predict.rs). The older `predictInput` / `stepVisual` linear prediction is separate.

**Shooting (lag-compensated hits).** With `[features] rewind = true`, give each target hit shapes, record where it is every tick, and cast the shooter's ray inside `onCommand`. The server tests it against every target where that shooter saw it:

```ts
class Fighter {
  id: i32 = 0;
  x: f32 = 0;
  y: f32 = 0;
  z: f32 = 0;
  yaw: f32 = 0;
}

class ArenaRoom extends Room {
  fighters: Map<i32, Fighter> = new Map<i32, Fighter>();

  onJoin(client: Client): void {
    const fighter = new Fighter();
    fighter.id = client.id;
    this.fighters.set(client.id, fighter);
    // part 1 = body, 2 = head, placed from the entity's origin (here its feet)
    this.ctx.rewind.hitCapsule(client.id, 1, 0.0, 0.3, 0.0, 0.0, 1.4, 0.0, 0.35);
    this.ctx.rewind.hitSphere(client.id, 2, 0.22, 0.0, 1.75, 0.0);
  }

  onTick(tick: i32, dt: f32): void {
    const all = this.fighters.values();
    for (let i = 0; i < all.length; i++) {
      const f = all[i];
      this.ctx.rewind.recordYaw(f.id, f.x, f.y, f.z, f.yaw);
    }
  }

  onCommand(client: Client, command: Reader, number: u32): void {
    // The command carries the aim; the origin is the server's own position.
    const dx = command.f32();
    const dy = command.f32();
    const dz = command.f32();
    const me = this.fighters.get(client.id);
    // 200: the weapon's range, or the distance to the nearest wall
    const hit = this.ctx.rewind.raycast(client, me.x, me.y + 1.6, me.z, dx, dy, dz, 200.0);
    if (hit.found) client.send("hit", hit.entityId.toString() + ":" + hit.part.toString());
  }

  onLeave(client: Client): void {
    this.fighters.delete(client.id);
    this.ctx.rewind.remove(client);
  }
}
```

On the web client, draw others with `room.interpolate(...)` (which reports the view delay) and send each shot with `room.sendCommand` (so the time it waits in the server's queue is counted). The rewind is the shooter's round trip, view delay and queue wait, at most `max_rewind_ms`.

- Shapes: `hitSphere`, `hitBox` (turns with the entity), `hitCapsule`; up to 16 per entity, 8192 entities per room. Add them once; `clearHitboxes` removes them.
- Pose: `recordYaw` (3D, about +Y), `recordAngle` (2D in x-y), `recordPose` (quaternion). `record` / `recordId` store a position with no rotation.
- Record every tick: an entity with no record within 2.5 ticks of the rewound moment cannot be hit.
- Players are recorded under `client.id` (numbered from 1), and the shooter's own entity is passed through. Give other entities ids that cannot collide, for instance from 1000000000.
- Walls stop rays, projectiles and blasts: `wallBox` (turned about +Y; `wallBoxTurned` takes a quaternion), `wallSphere`, `wallCapsule`, `clearWalls`; up to 4096, and they do not move. A shot a wall stops has `hit.blocked` and the point of impact.
- Validate the ray's origin against where the shooter really is, and limit the fire rate: the server casts whatever ray the room gives it.

**Projectiles and explosions.** Move a projectile yourself and test each tick's step, against everything as it is now:

```ts
const step = this.ctx.rewind.sweep(r.x, r.y, r.z, nextX, nextY, nextZ, 0.2, r.owner);
if (step.found || step.blocked) {
  // step.x, step.y, step.z: where the ball's centre is on contact
  const reached = this.ctx.rewind.blast(step.x, step.y, step.z, 5.0);
  for (let i = 0; i < reached.length; i++) {
    this.damage(reached[i].entityId, 100.0 * (1.0 - reached[i].distance / 5.0));
  }
}
```

`blast` lists each entity once, nearest first (at most 128), with the distance to its nearest part; parts behind a wall are spared unless `wallsShield` is `false`. Pass the shooter to judge it against what they saw. With 200 walls on an Apple Silicon Mac, a ray took about 14 µs among 64 two-part entities and 57 µs among 1024.

Rust rooms: `ctx.rewind_record_pose`, `add_hitbox` (`HitShape`), `clear_hitboxes`, `rewind_raycast`, `rewind_sweep` (also reports walls), `rewind_blast`, `add_wall`, `clear_walls` (shooter `0` is the present; name the entity to `ignore`).

**Area of interest (AssemblyScript rooms).** By default every player receives the whole state. Place objects, and say where each player looks from, and a player receives only the placed objects near them:

```ts
onJoin(client: Client): void {
  const player = new Player();
  this.state.players.set(client.sessionId, player);
  this.move(client, player, 0.0, 0.0);
}

move(client: Client, player: Player, x: f32, y: f32): void {
  player.x = x;
  player.y = y;
  this.ctx.interest.add(player, x, y);              // again whenever it moves
  this.ctx.interest.observe(client, x, y, 200.0);   // 0: netcode.aoi.view_radius
}
```

An object arriving or leaving shows as `onAdd` / `onRemove` on the client. It leaves only 15% beyond the radius, so one on the edge does not flicker. A player with no `observe` sees no placed object; objects never placed (scores, the map entries themselves) are public, and being near reveals nothing behind `.view()`. Place `Schema` objects held in a map or array; positions are 2D.

`this.ctx.interest.budget = 600;` limits the **unreliable** fields of placed objects to about 600 bytes per player per tick: nearer objects are updated more often and none is left out for good (about one extra repeat in sixty ticks comes on top). Reliable fields are always sent, so declare positions `.unreliable()` for the budget to act on them, but keep fields you predict reliable. A far object updated less often than the interpolation delay plus extrapolation may move in steps. `netcode.aoi.cell_size` and `view_radius` set the defaults (`aoi.enabled` is not used). Rust rooms do not have this.

The core also decides when a join has timed out, which closes are retried, how long to pause between attempts and which frames wait for the next connection ([session.rs](crates/cyg-client/src/session.rs), `cyg_client_session_*`), and it builds matchmaking paths and seat addresses ([matchmake.rs](crates/cyg-client/src/matchmake.rs)). It performs no I/O: an SDK reports what happened and carries out the actions it gets back. The web SDK does this over WebSocket, and the core's native UDP and WebSocket clients do it by themselves (see Seat tickets). `seatWsUrl` needs `await loadCygWasm()` first.

Also: `create`, `join`, `joinById`, `getAvailableRooms`, `consumeSeatReservation`, `reconnect(room.reconnectionToken)`.


- **Web / Browser (`cyg-web`, Recommended):** `wasm-bindgen` bindings in [sdk/client/web/pkg/](sdk/client/web/pkg/) (`cyg_web.js`, `cyg_web.d.ts`, `cyg_web_bg.wasm`) powered directly by `cyg-client`:
  ```js
  import init, { Client } from "./sdk/client/web/pkg/cyg_web.js";
  await init();

  const client = new Client("http://127.0.0.1:3000");
  client.setAuthToken(jwt);
  const rooms = await client.getAvailableRooms("game");
  const room = await client.joinOrCreate("game", JSON.stringify({ name: "alice" }));
  // Also available: client.create(...), client.join(...), client.joinById(...),
  // client.consumeSeatReservation(seat), client.reconnect(room.reconnectionToken)

  room.state.onAdd((view, id) => {
    view.listen("hp", (hp) => console.log(id, hp));
  });
  room.onEvent("Moved", (ev) => console.log(ev));

  // Prediction Option 1: JS callback
  const pred = room.predict(Number(room.sessionId), ["x", "y"], (vals, cmd) => {
    vals[0] += cmd[0] * 0.05;
  });

  // Prediction Option 2: Load your Rust shared step WASM (the `#[predict]` method of your room, built into `game.predict.wasm` by `cyg build`)
  // const pred = await room.predictWasm(Number(room.sessionId), ["x", "y"], "/shared_step.wasm");
  ```
- **Shared Rust Simulation (`cyg-shared-engine`):** Write `SimStep` / `Body2D` / `Body3D` / `FixedTimestep` / `reconcile` once in Rust for both `engine-sdk` servers and native/WASM clients, and optionally export a browser-ready prediction step. Typed form (recommended):

  ```rust
  use cyg_shared_engine::{PredictInput, PredictState};
  use engine_sdk::{self as cyg, AutoSync, Client, CygInput};

  #[derive(Default, AutoSync)]
  struct MainRoom {}

  #[derive(Default, PredictState)]          // scalars: f32, f64, ints, bool (each rides one f32 slot)
  struct Hero { x: f32, y: f32, #[predict(angle)] yaw: f32 }
  // The module exports its own field names (`cyg_fields`) and facings (`cyg_angles`), so JS needs no list:
  //   const pred = await room.predictWasm(id, "/game.predict.wasm");   // pred.fields: ["x", "y", "yaw"]
  // Derive it on the struct the server already syncs / simulates (e.g. `StateSync` + `PredictState`): no f32 mirror.

  #[derive(PredictInput, CygInput)]         // the same enum the room decodes: [variant_u8][fields_LE], no manual byte slicing
  enum Input { Move { dx: f32 } }

  #[cyg::room(max_clients = 16)]
  impl MainRoom {
      // Runs on the server and in the browser (game.predict.wasm). Must be pure. No `extern`, no export macro:
      // the room macro generates cyg_predict_step / cyg_vals_buf / cyg_cmd_buf from this one method.
      #[predict]
      fn step(hero: &mut Hero, input: &Input) { let Input::Move { dx } = *input; hero.x += dx; }

      #[on_step]                            // server-only reactions; call Self::step(..) to apply the same rule
      fn input(&mut self, client: Client, _number: u32, input: &Input) { /* Self::step(&mut hero, input) */ }
  }
  ```
  `#[predict(events = path::to::fn)]` (a `fn() -> Vec<u8>`) also exports `cyg_predict_events_ptr/len` for one-way events a step set off beyond its fields. One `#[predict]` per room; it takes no `self` (it runs in the browser too) and must be pure (`cyg build` verifies the tree-shaken `game.predict.wasm` imports nothing from the host).
  Undecodable commands are skipped. Prefer this over hand-written `PredictInput::decode(&[u8])`.
  **Drawing the predicted entity:** `@cyg/client/smooth` exports `PoseSmoother<F>` (generic over the channel names; `NumKeys<Entity>`), the critically-damped follower (`FOLLOW_MS` = 30) with short-way angle wrapping (`wrapPi`), a never-under-the-floor channel, teleport / frame-change snapping, the eased server correction (`owe`/`decay`) and a `smooth: false` mode. `sdk/client/web` is the publishable `@cyg/client` package (`package.json` `exports`: `.` → `pkg/cyg_web.js` + types, `./smooth`, `./cyg_web_bg.wasm`; `npm run build` regenerates `pkg/`).
- **World-aware prediction.** A step may take a third parameter, a read-only `&World` the client freezes with each input (server time, a start gate, cars, pickups). It is never sent; every rollback replays the command with the same bytes:

  ```rust
  use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};
  use engine_sdk::{self as cyg, AutoSync, Client, CygInput};

  #[derive(Default, PredictState)]
  struct Hero { x: f32 }
  #[derive(PredictInput, CygInput)]
  enum Input { Move { dx: f32 } }
  #[derive(Default, AutoSync)]
  struct MainRoom {}

  #[derive(Default, PredictWorld)]
  struct World { server_time: f64, go_at: f64, #[predict_world(max = 16)] cars: Vec<Car> } // Vec<T>: u16 count + elements
  #[derive(Default, PredictWorld)]
  struct Car { id: u32, x: f32, vx: f32 }

  // inside the room impl (a room has ONE `#[predict]`; this three-argument form replaces the two-argument one):
  #[cyg::room(max_clients = 16)]
  impl MainRoom {
      #[predict]
      fn step(hero: &mut Hero, input: &Input, world: &World) { /* two-argument steps are unchanged */ }
  }
  ```

  ```js
  const pred = await room.predictWasm(id, "/hero_step.wasm", {
    world: (ctx) => ({ server_time: room.serverTime, go_at, cars }), // ctx = { seq, entity, serverTime, tick }
  });
  pred.command(bytes);                          // snapshot taken now, frozen with this command
  pred.command(bytes, { world: snapshot });     // per-call override (an object, or raw bytes)
  pred.pendingWorlds;                           // frozen snapshots still held (until the server answers)
  ```

  The module exports `cyg_world_buf`, `cyg_world_schema_*` and `cyg_predict_step_world` next to the usual exports; a bad object (missing field, list over `max`, > 4 KiB) throws before anything is sent, and `worldVersion` catches a stale `.wasm`.
- **Lists in messages.** `#[derive(CygMessage)]` and `#[derive(CygInput)]` fields may be `Vec<T>` (scalar, `Vec2`/`Vec3`, `String`): a `u16` count then the elements (`defineMessage` type `"vec:u32"`, TypeScript `number[]`).
- **cyg-web parity.** The wasm-bindgen `Room` has the `cyg.js` netcode surface: `interpolate({ yaw: { angle: "radians", snap } }, { delay, extrapolate, curved })`, `reckon`, `spawnPredict`/`confirmSpawn`/`spawnPos`/`spawnServerId`/`spawnCount`, `predictEvent`/`confirmEvent`/`rejectEvent`/`hasPredictedEvent`, and nested `MapSchema`/`ArraySchema` access through `entity.collection(field)` / `entity.get(field)` / `state.collection(id)` (`CollectionView`: `kind`, `size`, `keys()`, `get()`, `has()`, `entries()`, `values()`).
- **`@cyg/client`** ([sdk/client/web/package.json](sdk/client/web/package.json)): the publishable package of the above (`import init, { Client } from "@cyg/client"`, `import { PoseSmoother } from "@cyg/client/smooth"`).
- **Web / Browser (Legacy):** [sdk/client/web/cyg.js](sdk/client/web/cyg.js) + `cyg_client.wasm` (TypeScript types in [cyg.d.ts](sdk/client/web/cyg.d.ts)).
- **C# (Unity / Godot):** Use [sdk/client/csharp/NativeMethods.g.cs](sdk/client/csharp/NativeMethods.g.cs) paired with the compiled `cyg-client` native shared library (`.so` / `.dll`).

---

## Build, Test & Verification

### Verification Layers

| Layer | Tooling | What It Proves |
|---|---|---|
| **Unit & Property Tests** | `cargo test` + `proptest` | Core invariants, bounds, and state-machine correctness |
| **Fuzzing** | `bolero` (`--test bolero_fuzz`) | Zero-panic guarantees on untrusted wire bytes, JWTs, TOML configs, and bitstreams |
| **Heap Allocation Profiling** | `dhat` (`--test dhat_alloc`) | **0 heap allocations** on hot paths (`engine-bus`, `engine-core`, `engine-physics`, `engine-schema`, `engine-spatial`, `engine-voice`, `engine-webrtc-protocol`) |
| **Mutation Testing** | `cargo-mutants` | Verifies unit tests actually catch injected logic/boundary faults |
| **Concurrency & Sim Network** | `turmoil`, `loom`, `shuttle` | Packet loss/jitter/partitions (`engine-net`, `engine-signaling`, `engine-server`) and lock-free race safety |

```bash
# Run workspace tests
cargo test -p cyg-client -p cyg-shared-engine -p engine-manager -p engine-sdk -p engine-sdk-macros -p engine-wasm -p engine-server

# Build cyg-web and regenerate sdk/client/web/pkg/
cargo build -p cyg-web --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir sdk/client/web/pkg target/wasm32-unknown-unknown/release/cyg_web.wasm

# Check cyg-shared-engine for wasm32
cargo check -p cyg-shared-engine --target wasm32-unknown-unknown

# Full-stack Rust guest + cyg-server + Web SDK E2E tests
cargo build -p cyg-server
node --test sdk/client/web/cyg_web_e2e.test.mjs
node --test sdk/client/web/rust_e2e.test.mjs

# Run Bolero fuzz harnesses across engine crates
cargo test --workspace --test bolero_fuzz

# Verify zero-allocation hot paths with DHAT
for crate in engine-bus engine-core engine-physics engine-schema engine-spatial engine-voice engine-webrtc-protocol; do
  cargo test -p "$crate" --test dhat_alloc
done

# Run mutation testing on a specific crate or file
cargo mutants --in-place -p engine-bus -- --lib
cargo mutants --in-place -p engine-signaling --file tls.rs -- --lib

# Install the AssemblyScript compiler (needed by the AssemblyScript tests)
(cd sdk/server/assemblyscript && npm install)

# Web SDK tests (set CYG_URL=http://127.0.0.1:3000 to include a live server test)
node --test sdk/client/web/cyg.test.mjs sdk/client/web/connection.test.mjs
# End-to-end: real server, AssemblyScript room and web SDK
cargo build -p cyg-server && node --test --test-force-exit sdk/client/web/e2e.test.mjs
# The same scenarios in a real browser: open the printed URL (add ?bench to measure)
node sdk/client/web/testing/serve.mjs
# After changing cyg-client, rebuild the browser module
cargo build -p cyg-client --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/cyg_client.wasm sdk/client/web/

# The Rust guest test also needs the wasm target
rustup target add wasm32-unknown-unknown

# Build shared client core (.so for Godot/Unity/Unreal + .wasm for Web)
cargo build -p cyg-client --release
cargo build -p cyg-client --target wasm32-unknown-unknown --release

# Run server (optional Tracy profiler: --features engine-server/tracy)
cargo run
```
