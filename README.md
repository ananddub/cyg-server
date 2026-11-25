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
    ├── server/assemblyscript/  # Colyseus v5-style AssemblyScript SDK + AST transform
    ├── client/web/             # Browser SDK (cyg.js + cyg_client.wasm)
    └── client/csharp/          # Auto-generated C# P/Invoke bindings (NativeMethods.g.cs)
```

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
