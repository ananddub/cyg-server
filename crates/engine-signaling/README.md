# `engine-signaling`

WebRTC signaling hub (SDP offer/answer & ICE candidate exchange) backed by concurrent `scc::HashMap` tables, an `axum` WebSocket router, and bounded TLS handshake acceptance.

---

## Architecture & Purpose

`engine-signaling` handles browser WebRTC session negotiation before peers transition onto direct `str0m` DataChannels:
- **Concurrent Hub (`hub.rs`):** `SignalHub` and `Authorizer` validate peer tokens and route SDP/ICE messages without lock contention.
- **Bounded TLS Listener (`tls.rs`):** `TlsListener` caps concurrent TLS handshakes (`MAX_HANDSHAKES = 1024`) with timeouts (`HANDSHAKE_TIMEOUT = 10s`) so slow clients cannot stall healthy peers.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting `SignalHub`, `Authorizer`, `signaling_router`, `TlsListener`, and signaling types. |
| [`src/hub.rs`](src/hub.rs) | `SignalHub` and `Authorizer` trait for peer registration and SDP/ICE routing. |
| [`src/router.rs`](src/router.rs) | `signaling_router` Axum WebSocket endpoints. |
| [`src/tls.rs`](src/tls.rs) | `TlsListener` with semaphore-bounded concurrent TLS handshakes. |
| [`src/types.rs`](src/types.rs) | `ClientAddr`, `PeerId`, `RoomId`, `SignalMsg`, `SignalError`, bounded by `engine_constants::signaling`. |

---

## Testing

```bash
cargo test -p engine-signaling
```
Includes `proptest` and `turmoil` simulated network tests.
