# `engine-core`

Core authoritative simulation traits, fixed-timestep clock, deterministic room RNG, input buffering, token-bucket rate limiting, and transform rewind / hitbox raycasting.

---

## Architecture & Purpose

`engine-core` defines the foundational building blocks shared by native and WASM simulation rooms:
- **Deterministic Simulation:** `FixedClock`, `TickRunner`, and `RoomRng` (`rand_chacha`) ensure reproducible ticks.
- **Transform Rewind (`rewind.rs`):** Power-of-2 circular transform history (`ringbuffer`) with `glam` SIMD math for lag-compensated raycasts and blast checks.
- **Rate Limiting (`rate_limit.rs`):** Per-session `governor` rate limits preventing input/message flooding.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | `Room` trait (`on_create`, `on_join`, `on_tick`, `on_input`, `on_leave`, `on_dispose`), `StepContext`, `SessionId`. |
| [`src/components.rs`](src/components.rs) | ECS components (`EntityId`, `Position2D`, `Position3D`, etc.) for `bevy_ecs`. |
| [`src/tick.rs`](src/tick.rs) | `FixedClock` and `TickRunner` for fixed-dt accumulator stepping. |
| [`src/input.rs`](src/input.rs) | `InputData`, `PlayerInput`, `PlayerInputBuffer` for sequenced player commands. |
| [`src/hitbox.rs`](src/hitbox.rs) | Primitive `Hitbox` and `Shape` geometry + `ray_sphere` intersection math. |
| [`src/rewind.rs`](src/rewind.rs) | `RewindManager`, `EntityHistory`, `TransformSnapshot`, `RayHit`, bounded by `engine_constants::core`. |
| [`src/rate_limit.rs`](src/rate_limit.rs) | `MessageRateLimits` and `RateDecision` using `governor`. |
| [`src/rng.rs`](src/rng.rs) | Seeded `RoomRng` for deterministic gameplay randomness. |

---

## Key Constants

Re-exported from [`engine-constants`](../engine-constants/README.md) (`engine_constants::core`):
- `MAX_REWIND_ENTITIES` (`8_192`)
- `MAX_HITBOXES` (`16`)
- `MAX_WALLS` (`4_096`)
- `STALE_TICKS` (`2.5`)

---

## Testing

```bash
cargo test -p engine-core
```
