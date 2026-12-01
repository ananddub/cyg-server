# `engine-server`

Authoritative game host orchestrating the pinned simulation loop, multi-transport `mio` I/O pump, Colyseus-style HTTP `/matchmake` API, HS256 JWT auth, async HMAC-signed database webhooks, and the WASM epoch watchdog.

---

## Architecture & Purpose

`engine-server` ties all engine crates into a single high-throughput server runtime:
- **Pinned Simulation Loop (`sim.rs`):** Drives active WASM/native rooms at fixed tick rates, processes sequenced player command queues (`commands.rs`), and spawns the `cyg-watchdog` thread.
- **Multi-Transport Net Plane (`net/`):** Single pinned I/O loop multiplexing UDP, WebSocket, WebRTC (`str0m`), QUIC (`quinn-proto`), and 3D proximity voice (`net/voice.rs`).
- **Matchmaking & Auth (`matchmake.rs`, `auth.rs`, `rooms.rs`):** HTTP `/matchmake` (`joinOrCreate`, `create`, `join`, `rooms`), HS256 JWT validation, IP rate-limiting, and group/party queue matching.
- **Async Database Webhooks (`webhook.rs`):** Non-blocking HTTP POST delivery signed with `X-Cyg-Signature` (HMAC-SHA256).

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting `GameHost`, `ServerError`, `PacketKind`, `classify_packet`, `run_mio_udp_pump`, optional `tracy_layer`. |
| [`src/host.rs`](src/host.rs) | `GameHost` lifecycle startup, thread spawning, and graceful shutdown (`WEBHOOK_SHUTDOWN_GRACE`). |
| [`src/sim.rs`](src/sim.rs) | `SimLoopCtx`, `run_sim_loop`, `spawn_watchdog`, trap isolation (`MAX_CONSECUTIVE_TRAPS = 3`). |
| [`src/commands.rs`](src/commands.rs) | Per-player `CommandQueue` with credit/backlog smoothing (`MAX_COMMAND_BACKLOG`, `MAX_COMMANDS_PER_TICK`) and a short gap hold (`MAX_COMMAND_GAP_HOLD_TICKS`): a command that arrives after its successor runs in order instead of being dropped. |
| [`src/matchmake.rs`](src/matchmake.rs) | Axum `/matchmake` router, seat reservation TTL, lobby event log, IP rate limiting. |
| [`src/auth.rs`](src/auth.rs) | HS256 JWT verification (`verify_hs256`, `AuthError`). |
| [`src/rooms.rs`](src/rooms.rs) | Matchmaker group queue & seat allocation helpers. |
| [`src/webhook.rs`](src/webhook.rs) | `Webhooks` async HTTPS dispatcher signed with HMAC-SHA256. |
| [`src/net/`](src/net/mod.rs) | `pump.rs` (I/O loop), `state.rs` (peer routes & RTT filter), `demux.rs`, `udp.rs`, `ws.rs`, `webrtc.rs`, `quic.rs`, `voice.rs`, `options.rs`. |
| [`src/error.rs`](src/error.rs) | `ServerError` top-level error variants. |

---

## Testing

```bash
cargo test -p engine-server
```
Includes integration suites for `command_tests`, `feature_tests`, `rtt_tests`, `security_tests`, `udp_session_tests`, `ws_session_tests`, and `turmoil`/`shuttle` concurrency tests.

## Public IP (NAT)

`control.public_ip` (or `cyg-server --public-ip`) adds `public_ip:<udp port>` as an extra WebRTC ICE host candidate next to the local one (`PumpOptions::public_ip`). An unparsable value fails boot with `ServerError::InvalidPublicIp`.
