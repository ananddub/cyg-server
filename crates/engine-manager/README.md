# `engine-manager`

Central room lifecycle registry, seat reservation tickets, hibernation/idle reaping, managed thread supervision, and per-tick latency telemetry.

---

## Architecture & Purpose

`engine-manager` coordinates active rooms across the server without blocking simulation loops:
- **Concurrent Registry (`scc::HashMap` + `FxBuildHasher`):** Lock-free / fine-grained concurrent lookup of active rooms, seat reservations, and player counts.
- **Thread Supervision:** Manages OS threads with optional CPU core affinity (`core_affinity`) and clean shutdown signaling.
- **Telemetry:** Records tick execution times with `hdrhistogram` for p50/p95/p99 latency reporting.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `RoomRegistry`, `SeatTicket`, `TickTelemetry`, `ThreadSupervisor`, `ManagerError`. |
| [`src/rooms.rs`](src/rooms.rs) | `RoomRegistry`, `RoomMeta`, `RoomSummary`, `SeatTicket`, `is_valid_room_name`, `random_room_id`, `MAX_ROOM_NAME_LEN`. |
| [`src/threads.rs`](src/threads.rs) | `ThreadSupervisor` and `ThreadState` for spawning, pinning, and tracking worker threads. |
| [`src/telemetry.rs`](src/telemetry.rs) | `TickTelemetry` and `TelemetrySummary` using `hdrhistogram`. |
| [`src/error.rs`](src/error.rs) | `ManagerError` error types for room capacity, invalid names, and seat failures. |

---

## Dependencies & Constants

- Depends on `engine-bus`, `engine-config`, and [`engine-constants`](../engine-constants/README.md) (`MAX_ROOM_NAME_LEN = 64`).

---

## Testing

```bash
cargo test -p engine-manager
```
Includes concurrency tests powered by `loom` and `shuttle`.
