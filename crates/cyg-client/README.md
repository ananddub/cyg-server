# `cyg-client`

Shared CYG client core compiled to both **C-ABI native libraries** (`.so`/`.dll`/`.dylib` for Godot, Unity, Unreal, C/C++) and **`wasm32`** (for the Web SDK).

---

## Architecture & Purpose

`cyg-client` implements the complete client-side netcode stack:
- **Clock & Interpolation (`clock.rs`, `interpolation.rs`):** Server clock synchronization over pings/pongs and render-time snapshot interpolation (linear, curved/Hermite, short-way angle wrapping, teleport snapping).
- **Client-Side Prediction & Reconciliation (`prediction.rs`, `predictor.rs`, `sim_reconciler.rs`):** Input buffering, authoritative server reconciliation, smooth error decay, and composite world rollback (`SimReconciler`).
- **Drift, Dead Reckoning & Predicted Spawns/Events (`drift.rs`, `spawns.rs`, `predicted_events.rs`):** Misprediction drift classification, velocity/angular dead reckoning, optimistic local spawns with FIFO/token correlation, and predicted UI/sim event TTLs.
- **Session & Transport (`session.rs`, `matchmake.rs`, `net.rs`, `websocket.rs`):** Automatic reconnection with exponential backoff, seat token resumption, reliable command retransmission, and native UDP/WS transport.
- **Cross-Language FFI (`ffi/`):** C-ABI bindings (with `build.rs` generating `NativeMethods.g.cs` for C#).

---

## Module Breakdown

| File / Dir | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting client state, prediction, drift, spawns, reconciler, and session APIs. |
| [`src/core/`](src/core/mod.rs) | Protocol decode/encode, `ClientState`, entity/collection `apply.rs`, `command.rs`, `event.rs`, `predict.rs`, `smoothing.rs`, `connection.rs`. |
| [`src/ffi/`](src/ffi/mod.rs) | C-ABI exports (`changes.rs`, `clock.rs`, `command.rs`, `encode.rs`, `events.rs`, `lifecycle.rs`, `matchmake.rs`, `net.rs`, `predict.rs`, `prediction.rs`, `query.rs`, `session.rs`, `smoothing.rs`). |
| [`src/clock.rs`](src/clock.rs) | Client-server clock offset & burst ping estimation. |
| [`src/interpolation.rs`](src/interpolation.rs) | Snapshot interpolation and angle-aware smoothing. |
| [`src/prediction.rs`](src/prediction.rs) & [`src/predictor.rs`](src/predictor.rs) | `PredictionState`, `InterpBuffer`, `PredictedInput`, reconciliation & error easing. |
| [`src/sim_reconciler.rs`](src/sim_reconciler.rs) | `SimReconciler`, `SimBinding` for multi-field world rollback. |
| [`src/core/reconcile.rs`](src/core/reconcile.rs) | Tick order of state (per-field staleness guard) and ack `(number, tick)` matched to the state *of that tick*: every received value is kept with its tick, a tick counts as complete once its unreliable frame (or two ticks after it) is in, and a frame completing an adopted tick is adopted again. Needs reliable-channel frames flagged (`feed_datagram_on`). |
| [`src/drift.rs`](src/drift.rs) | `Drift`, `DriftStatus`, and dead-reckoning extrapolation. |
| [`src/spawns.rs`](src/spawns.rs) & [`src/predicted_events.rs`](src/predicted_events.rs) | `SpawnStore` and `PredictedEventStore` for optimistic local actions. |
| [`src/session.rs`](src/session.rs) & [`src/matchmake.rs`](src/matchmake.rs) | Room seat lifecycle, reconnection policy, and URL/token parsing. |
| [`src/changes.rs`](src/changes.rs) | Diff mirror tracking entity creation/update/removal callbacks. |
| [`src/net.rs`](src/net.rs) & [`src/websocket.rs`](src/websocket.rs) | Native UDP and WebSocket client transports (`#[cfg(not(target_arch = "wasm32"))]`). |

---

## Testing

```bash
cargo test -p cyg-client
```
Includes unit, FFI C-ABI, `turmoil` partition/jitter, and `proptest` suites (101+ tests).

## Input frames

`ClientState::encode_input` prefixes the payload with `tag::INPUT` (`0x0A`) so that the server can tell an input from a named message (`0x02`) whatever the first byte of the input is (a typed `CygInput` variant at index 2 used to be dropped as a message).
