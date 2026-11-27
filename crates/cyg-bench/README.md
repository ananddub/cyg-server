# `cyg-bench`

Criterion micro-benchmark suite covering every performance-critical subsystem of the `cyg-server` engine.

---

## Benchmarks Included

| Benchmark File | Target Crate(s) | What It Measures |
|---|---|---|
| [`benches/bus.rs`](benches/bus.rs) | `engine-bus` | Lock-free SPSC/MPMC channel throughput and delta shedding. |
| [`benches/core.rs`](benches/core.rs) | `engine-core` | Rewind history lookups, raycasts, and fixed-tick stepping. |
| [`benches/manager.rs`](benches/manager.rs) | `engine-manager` | Concurrent `RoomRegistry` lookups and ticket operations. |
| [`benches/nav.rs`](benches/nav.rs) | `engine-nav` | 2D A* grid and 2D/3D navmesh pathfinding queries. |
| [`benches/physics.rs`](benches/physics.rs) | `engine-physics` | 2D & 3D Rapier world stepping (empty vs 50 bodies). |
| [`benches/protocol.rs`](benches/protocol.rs) | `engine-webrtc-protocol` | Frame encode/decode, fragmentation, and quantization. |
| [`benches/sdk_client.rs`](benches/sdk_client.rs) | `cyg-client`, `engine-sdk` | Client state decoding, prediction, and interpolation. |
| [`benches/spatial.rs`](benches/spatial.rs) | `engine-spatial` | KD-Tree radius/Top-K queries and AOI updates. |
| [`benches/view.rs`](benches/view.rs) | `engine-schema` | `StateView` enter/exit diffing and `filter_batch_for_view_into`. |
| [`benches/voice.rs`](benches/voice.rs) | `engine-voice` | 3D proximity voice packet routing. |
| [`benches/wasm.rs`](benches/wasm.rs) | `engine-wasm` | Wasmtime room instantiation and guest tick overhead. |

---

## Running Benchmarks

Run all benchmarks or a specific target:

```bash
cargo bench -p cyg-bench
cargo bench -p cyg-bench --bench view
```
