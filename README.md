# CYG Server (From Scratch)

Authoritative, single-binary multiplayer game server platform written in Rust.

## Workspace Architecture

```
cyg-server/
├── Cargo.toml                  # Workspace manifest
├── src/
│   └── main.rs                 # Server entrypoint
└── crates/
    ├── engine-bus/             # Lock-free inter-thread message bus
    ├── engine-config/          # Server configuration schema & parser
    ├── engine-schema/          # Reactive state schema & descriptors
    ├── engine-webrtc-protocol/ # Packed binary DataChannel game protocol
    ├── engine-spatial/         # Spatial partitioning, KD-Tree, AOI indexing
    ├── engine-voice/           # 3D spatial proximity Opus voice chat
    ├── engine-nav/             # 2D & 3D NavMesh A* pathfinding
    ├── engine-core/            # Simulation traits, tick timer, input clock
    ├── engine-physics/         # Rapier 2D & 3D physics integration
    ├── engine-wasm/            # Wasmtime sandbox runtime & rollback buffer
    ├── engine-signaling/       # WebRTC signaling hub (SDP/ICE)
    ├── engine-net/             # Raw mio UDP transport & WebRTC DataChannels
    ├── engine-manager/         # Server & room lifecycle state machine
    └── engine-server/          # Authoritative game host & execution loop
```

## Quick Start

```bash
# Check compilation
cargo check

# Run the server
cargo run
```
