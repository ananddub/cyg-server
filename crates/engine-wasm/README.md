# `engine-wasm`

Wasmtime Core WASM sandbox runtime with pooling memory allocator, asynchronous **epoch interruption watchdog**, state-sync store, and full host bridges (Physics 2D/3D, Spatial AOI, Navigation, Voice, Webhooks).

---

## Architecture & Purpose

`engine-wasm` runs untrusted or studio-authored game logic inside isolated `.wasm` sandboxes (`wasm32-unknown-unknown`):
- **Multi-Tenant Safety (`runtime.rs`, `room.rs`):**
  - **Epoch Interruption Watchdog:** `wasmtime_cfg.epoch_interruption(true)` + per-call `store.set_epoch_deadline(epoch_deadline)` ensures infinite loops or runaway guest ticks are trapped (`wasmtime::Trap::Interrupt`) without blocking the host thread.
  - **Pooling Allocator:** Pre-allocates bounded room memories (`wasm_max_memory_mb`) to prevent OOM and minimize instantiation latency.
- **Host Bridges (`host.rs`, `state.rs`):** Exposes `env` host functions for `host_abi_version`, messaging, delta & in-band schema sync (`schema_dirty`), 2D/3D physics stepping & raycasts (`host_physics_raycast`, `host_physics3d_raycast`), spatial queries, navmesh pathfinding, and async webhooks.
- **State Sync & Interest (`sync/`):** Tracks entity fields, collections, dirty unreliable refreshes, view graphs, and spatial AOI hysteresis (`LEAVE_FACTOR = 1.15`).

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting `WasmRuntime`, `WasmRoom`, `WasmPreInstance`, `HostState`, `SyncState`, `WasmError`. |
| [`src/runtime.rs`](src/runtime.rs) | `WasmRuntime`, Wasmtime `Engine` config, pooling allocator, module cache, `tick_epoch()`. |
| [`src/room.rs`](src/room.rs) | `WasmRoom` guest lifecycle calls (`on_create`, `on_join`, `on_tick`, `on_input`, `on_leave`) with epoch deadlines. |
| [`src/host.rs`](src/host.rs) | Host ABI bindings (`env`) bridging guest calls to physics, spatial, nav, webhooks, and outbound messaging. |
| [`src/state.rs`](src/state.rs) | `HostState`, `OutboundDelta`, `ListingRequest`, and guest quota bounds from `engine_constants::wasm`. |
| [`src/sync/mod.rs`](src/sync/mod.rs) | `SyncState`, `EntityVal`, `MAX_ENTITY_FIELDS`, `MAX_COLLECTION_ELEMENTS`. |
| [`src/sync/flush.rs`](src/sync/flush.rs) | State frame flushing (`FRAME_BYTES = 48 KB`, `UNRELIABLE_REFRESH_FLUSHES = 60`). |
| [`src/sync/interest.rs`](src/sync/interest.rs) | Spatial AOI interest tracking with hysteresis (`LEAVE_FACTOR = 1.15`). |
| [`src/sync/views.rs`](src/sync/views.rs) | Per-player `StateView` graph filtering (`MAX_VIEW_NODES`, `MAX_VIEW_CHANGES`). |
| [`src/sync/store.rs`](src/sync/store.rs) & [`value.rs`](src/sync/value.rs) | Typed field/collection storage for synced guest entities. |
| [`src/error.rs`](src/error.rs) | `WasmError` wrapping Wasmtime traps and memory bounds errors. |

---

## Testing

```bash
cargo test -p engine-wasm
```
Includes infinite-loop epoch interruption tests (`core_wasm_epoch_watchdog_interrupts_infinite_loop`) and `shuttle` concurrency tests.
