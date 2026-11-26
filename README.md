# CYG Server

Authoritative, single-binary multiplayer game server & shared client SDK written in Rust + Core WebAssembly.

## Workspace Architecture

```text
cyg-server/
├── Cargo.toml                  # Workspace manifest (clang+mold, LTO release profile)
├── src/main.rs                 # Server entrypoint
├── crates/
│   ├── cyg-client/             # Shared client core (.so C-ABI + .wasm): UDP ARQ, schema, prediction, interp
│   ├── engine-bus/             # Lock-free inter-thread bus (crossbeam + rtrb SpscChannel)
│   ├── engine-config/          # GameConfig & optional per-room FeaturesConfig
│   ├── engine-core/            # FixedClock, RoomRng, RateLimiter, RewindManager
│   ├── engine-manager/         # RoomRegistry, seat reservations, lock/capacity, idle reaping
│   ├── engine-nav/             # 2D/3D NavMesh A* pathfinding
│   ├── engine-net/             # mio UDP (recvmmsg/sendmmsg + ARQ), WebRTC (str0m), QUIC, WS
│   ├── engine-physics/         # Rapier 2D & 3D physics (optional per-room)
│   ├── engine-schema/          # Schema descriptors, dirty masks, reliable/unreliable split
│   ├── engine-sdk/             # Rust Core WASM guest SDK (GameRoom, define_state!, MapTracker)
│   ├── engine-server/          # GameHost, pinned sim loop, /matchmake HTTP API, built-in rooms
│   ├── engine-signaling/       # WebRTC signaling hub (SDP/ICE)
│   ├── engine-spatial/         # 2D/3D KD-Tree AOI spatial index (optional per-room)
│   ├── engine-voice/           # 3D spatial proximity Opus voice chat
│   ├── engine-wasm/            # Wasmtime Core WASM runtime, .cwasm AOT cache, epoch watchdog
│   └── engine-webrtc-protocol/ # Zero-copy 8-byte FrameHeader, fragmentation, quantization
└── sdk/
    ├── server/assemblyscript/  # Colyseus-style AssemblyScript SDK (defineRoom, RoomPlugin, Schema, Nav, Rewind)
    ├── client/web/             # Browser SDK (cyg.js + cyg_client.wasm)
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
    SERVER --> PROTO["engine-webrtc-protocol (8B FrameHeader, Fragmentation)"]

    %% Sub-crate dependencies
    NET --> BUS
    NET --> CFG
    NET --> PROTO

    MGR --> BUS
    MGR --> CFG

    PROTO --> SCHEMA["engine-schema (Schema Descriptors, Dirty Masks)"]

    WASM --> CFG
    WASM --> CORE
    WASM --> NAV["engine-nav (2D/3D A* Pathfinding)"]
    WASM --> PHYS["engine-physics (Rapier 2D & 3D)"]
    WASM --> SPATIAL["engine-spatial (Kiddo 2D/3D KD-Tree AOI)"]

    PHYS --> CORE
    SPATIAL --> CFG
    VOICE["engine-voice (3D Proximity Opus Voice)"] --> SPATIAL

    %% Guest Room SDKs & Client SDKs
    subgraph GUEST["Guest Room Modules (Compiled to .wasm)"]
        AS["sdk/server/assemblyscript/cyg.ts (defineRoom, RoomPlugin, Schema)"]
        RSDK["engine-sdk (Rust GameRoom, Relay/Queue/Lobby, PluginSet)"]
    end
    AS -. "runs inside" .-> WASM
    RSDK -. "runs inside" .-> WASM

    subgraph CLIENT["Client SDKs"]
        CC["cyg-client (.so / .wasm Client Core)"]
        WEB["sdk/client/web (cyg.js)"]
        CS["sdk/client/csharp (NativeMethods.g.cs)"]
    end
    WEB --> CC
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
| **`engine-bus`** | Lock-free inter-thread message bus (`crossbeam` + `rtrb` SPSC queues) | None |
| **`engine-core`** | `FixedClock`, deterministic `RoomRng`, `RateLimiter`, `RewindManager` (RTT lag compensation) | None |
| **`engine-config`** | `GameConfig`, `LifecycleConfig`, and per-room `FeaturesConfig` (`spatial_2d`, `physics_2d`, `nav_2d`, `rewind`, etc.) | None |
| **`engine-schema`** | Field descriptors (`t.number`, `t.int32`, `t.string`, `t.array`, `t.map`), dirty masks, reliable/unreliable split | None |
| **`engine-webrtc-protocol`** | Zero-copy 8-byte `FrameHeader`, packet fragmentation, quantization | `engine-schema` |
| **`engine-spatial`** | 2D & 3D KD-Tree (`kiddo`) Area-of-Interest spatial index | `engine-config` |
| **`engine-physics`** | Rapier 2D & 3D rigid-body/collider simulation | `engine-core` |
| **`engine-nav`** | 2D grid & 2D/3D NavMesh A* pathfinding (`NavGrid2D`, `NavMesh2D`, `NavMesh3D`) | None |
| **`engine-voice`** | 3D spatial proximity Opus voice routing | `engine-spatial` |
| **`engine-signaling`** | HTTP WebRTC SDP/ICE signaling router | None |
| **`engine-sdk`** | Rust guest WASM SDK (`GameRoom`, `PluginSet`, `RoomPlugin`, `RelayRoom`, `QueueRoom`, `LobbyRoom`) | None (guest-side) |
| **`cyg-client`** | Shared client core (`.so` C-ABI + `.wasm`): UDP ARQ, schema decode, prediction, interpolation | None (client-side) |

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

> **Optional Subsystems (`FeaturesConfig`)**: Expensive host subsystems (`spatial_2d`, `spatial_3d`, `physics_2d`, `physics_3d`, `nav_2d`, `rewind`) are **disabled (`false`) by default** so rooms pay zero memory/CPU cost unless enabled in `GameConfig.features`.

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
# export { alloc, on_create, on_dispose, on_drop, on_input, on_join, on_leave, on_reconnect, on_tick } from "./cyg";
npx asc game.ts --outFile build/game.wasm --runtime incremental --optimize
```

Use the `incremental` runtime. `stub` never frees memory, so a room using it runs out of memory under input traffic.

3. For state-synced fields with `@schema` (`Schema`, `MapSchema`, `ArraySchema`, `t.string`, `t.array`, `.unreliable()`), see [example.ts](sdk/server/assemblyscript/example.ts).

---

### 3. Write Game Rooms in Rust (`engine-sdk`, Optional)

If you prefer Rust for your WASM rooms (`wasm32-unknown-unknown`):

```rust
use engine_sdk::{export_game_room, GameRoom, PluginSet, QueueRoom, RoomContext};

// Export a built-in room directly:
// export_game_room!(RelayRoom);
// export_game_room!(LobbyRoom);

struct Matchmaker {
    queue: QueueRoom,
    plugins: PluginSet,
}

impl Default for Matchmaker {
    fn default() -> Self {
        Self {
            queue: QueueRoom::new(4, 300).with_mmr(100, 10),
            plugins: PluginSet::new(),
        }
    }
}

impl GameRoom for Matchmaker {
    fn plugins(&mut self) -> Option<&mut PluginSet> { Some(&mut self.plugins) }
    fn on_join(&mut self, ctx: &RoomContext, pid: i32) { self.queue.on_join(ctx, pid); }
    fn on_tick(&mut self, ctx: &RoomContext, tick: i32, dt: f32) { self.queue.on_tick(ctx, tick, dt); }
    fn on_leave(&mut self, ctx: &RoomContext, pid: i32) { self.queue.on_leave(ctx, pid); }
}

export_game_room!(Matchmaker);
```

---

### 4. Built-in Native Rooms (No WASM Required)

Even without loading any `.wasm` file, `engine-server` provides three zero-WASM built-in rooms by name ([rooms.rs](crates/engine-server/src/rooms.rs)):
- **`relay`**: Forwards inputs/messages between connected peers.
- **`queue`**: Groups waiting players by batch size (`max_players`) or wait timeout (`max_wait_ticks`).
- **`lobby`**: Sends live room counts from `RoomRegistry`.

---

### 5. HTTP Matchmaking & Lobby API

| Method & Path | Purpose | Response |
|---|---|---|
| `POST /matchmake/joinOrCreate/{room}` | Join existing room or create it, reserving a 15s seat ticket | `{ room, wsPort, reserved, seatToken, expiresMs }` |
| `POST /matchmake/create/{room}` | Create a new room (409 if exists) + reserve seat ticket | `{ room, wsPort, reserved, seatToken, expiresMs }` |
| `POST /matchmake/join/{room}` | Reserve seat ticket in existing room (404 if missing) | `{ room, wsPort, reserved, seatToken, expiresMs }` |
| `POST /matchmake/consume/{token}` | Claim & validate a seat ticket before TTL expiry. The token is spent: do not also connect with it | `{ room, wsPort, ok }` |
| `GET /matchmake/rooms` | Snapshot list of active rooms (`id`, `variant`, `clients`, `maxClients`, `locked`) | JSON array |
| `GET /matchmake/lobby/events?since={seq}` | Long-poll (25s) for `created` / `updated` / `removed` room events. Pass the last `seq` seen so none are missed | `{ seq, kind, roomId, room }` or `204` |
| `GET /metrics` | Room, client and tick latency metrics (Prometheus text) | text |

Room names are 1-64 characters of `A-Z a-z 0-9 _ . : -`. Room creation is rate limited by `control.rate_limit_rps` and `control.rate_limit_burst` (`429` when exceeded).

### Seat tickets

A seat token places a client in the matched room:

- **WebSocket**: connect to `ws://host:{wsPort}{wsPath}?seatToken={token}`.
- **UDP, QUIC, WebRTC**: send a `Join` frame (opcode 8, reliable, body = token) first. `cyg-client` does this with `cyg_client_join`.

By default a ticket is **optional**, so anyone can join. Set `require_seat_ticket = true` (or `CYG_REQUIRE_SEAT_TICKET=true`) to refuse peers without one. Use it on any public server: without it, spoofed UDP addresses can fill rooms.

A room that calls `allowReconnection` holds the seat; the player resumes it by connecting again with the same token.

---

### 6. Client SDKs

- **Web / Browser**: Use [sdk/client/web/cyg.js](sdk/client/web/cyg.js) + `cyg_client.wasm` (TypeScript types in [cyg.d.ts](sdk/client/web/cyg.d.ts)).
- **C# (Unity / Godot)**: Use [sdk/client/csharp/NativeMethods.g.cs](sdk/client/csharp/NativeMethods.g.cs) paired with the compiled `cyg-client` native shared library (`.so` / `.dll`).

---

## Build, Test & Verification

```bash
# Run workspace tests
cargo test -p cyg-client -p engine-manager -p engine-sdk -p engine-wasm -p engine-server

# Install the AssemblyScript compiler (needed by the AssemblyScript tests)
(cd sdk/server/assemblyscript && npm install)

# Web SDK tests (set CYG_URL=http://127.0.0.1:3000 to include a live server test)
node --test sdk/client/web/cyg.test.mjs

# The Rust guest test also needs the wasm target
rustup target add wasm32-unknown-unknown

# Build shared client core (.so for Godot/Unity/Unreal + .wasm for Web)
cargo build -p cyg-client --release
cargo build -p cyg-client --target wasm32-unknown-unknown --release

# Run server (optional Tracy profiler: --features engine-server/tracy)
cargo run
```
