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

## AssemblyScript Room Example

Rooms compile to lean Core WASM (`asc --runtime stub --transform ./transform.mjs`) with zero JS engine overhead:

```ts
import { Client, MapSchema, Messages, Room, Schema, schema, t } from "./cyg";

const Player = schema({
  x: t.number().default(0).unreliable(),
  y: t.number().default(0).unreliable(),
  hp: t.int32().default(100),
});

const MyRoomState = schema({
  players: t.map(Player),
});

class MoveMsg {
  x: f32 = 0;
  y: f32 = 0;
}

export class MyRoom extends Room {
  state: MyRoomState = new MyRoomState();

  messages: Messages = {
    move: (client: Client, message: MoveMsg) => {
      const player = this.state.players.get(client.sessionId);
      if (!player) { return; }
      player.x = message.x;
      player.y = message.y;
    },
  };

  onJoin(client: Client): void {
    this.state.players.set(client.sessionId, new Player());
    this.broadcast("chat", `${client.sessionId} joined.`);
  }

  onLeave(client: Client): void {
    this.state.players.delete(client.sessionId);
  }
}
```

## Quick Start & Verification

```bash
# Run server & client core tests
cargo test -p cyg-client -p engine-wasm -p engine-server

# Build shared client core (.so for Godot/Unity/Unreal + .wasm for Web)
cargo build -p cyg-client --release
cargo build -p cyg-client --target wasm32-unknown-unknown --release

# Compile AssemblyScript example room
cd sdk/server/assemblyscript
asc example.ts --outFile build/example.wasm --runtime stub --optimize --transform ./transform.mjs

# Run server (optional Tracy profiler: --features engine-server/tracy)
cargo run
```
