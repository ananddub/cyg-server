# `engine-bus`

Lock-free internal communication bus connecting the pinned simulation loop, network I/O pump, voice router, webhook dispatcher, and room manager.

---

## Architecture & Purpose

`engine-bus` decouples high-frequency 60Hz/128Hz game simulation threads from async Tokio/network I/O threads using bounded, lock-free SPSC/MPMC channels (`rtrb`, `crossbeam-channel`) and monotonic nanosecond timestamps (`quanta`).

- **Zero-Blocking Simulation:** Simulation threads never `.await` or block on I/O; outbound deltas, voice packets, and webhook requests are pushed non-blockingly onto bounded channels.
- **Backpressure & Memory Protection:** Outbound delta queues enforce `DELTA_SOFT_LIMIT` (shed unreliable deltas) and `DELTA_HARD_LIMIT` (shed all deltas to prevent OOM).

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `Bus`, `Channel`, `RingChannel`, `SpscChannel`, and init types. |
| [`src/clock.rs`](src/clock.rs) | Monotonic nanosecond clock (`mono_ns`) backed by `quanta`. |
| [`src/bus/channel.rs`](src/bus/channel.rs) | Bounded lock-free channel abstractions (`Channel`, `RingChannel`, `SpscChannel`). |
| [`src/bus/global.rs`](src/bus/global.rs) | Re-exports channel capacity & backpressure bounds from `engine_constants::bus`. |
| [`src/bus/init.rs`](src/bus/init.rs) | `Bus` struct wiring all bidirectional queues (commands, deltas, webhooks, seats, stats, voice). |
| [`src/bus/implement.rs`](src/bus/implement.rs) | Non-blocking send/drain helpers (`send_delta`, `try_recv`, shedding logic). |
| [`src/init/frames.rs`](src/init/frames.rs) | Wire frame types (`InputMsg`, `OutFrame`, `Via`, `FrameKind`, `MAX_INPUT_BYTES`). |
| [`src/init/msg.rs`](src/init/msg.rs) | Internal control messages (`RoomPhase`, `WebhookRequest`, `WebhookReply`, `VoiceCommand`, etc.). |

---

## Dependencies & Constants

- Depends on [`engine-constants`](../engine-constants/README.md) (`engine_constants::bus::*`).
- Key bounds: `MAX_INPUT_BYTES` (`16 KB`), `COMMAND_CAP` (`4096`), `WEBHOOK_CAP` (`4096`), `DELTA_SOFT_LIMIT` (`65,536`), `DELTA_HARD_LIMIT` (`262,144`).

---

## Testing

```bash
cargo test -p engine-bus
```
Includes concurrency verification tests with `loom` and `shuttle`.
