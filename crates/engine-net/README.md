# `engine-net`

Pure synchronous / sans-I/O multi-transport network plane supporting `mio` UDP (`SO_REUSEPORT`), `mio` + `tungstenite` WebSockets, `str0m` WebRTC DataChannels, and `quinn-proto` QUIC.

---

## Architecture & Purpose

`engine-net` isolates all transport protocol state machines from async runtimes, allowing `engine-server` to drive UDP, WebSocket, WebRTC, and QUIC inside a deterministic, pinned I/O loop without `tokio` task overhead on the hot path.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting UDP, WS, WebRTC, QUIC, and TLS helpers. |
| [`src/udp/socket.rs`](src/udp/socket.rs) | `MioUdpTransport` with `SO_REUSEPORT` per-core sharding and `quinn-udp` batch `RecvMeta`. |
| [`src/udp/mod.rs`](src/udp/mod.rs) | `MioPoller`, `UDP_TOKEN`, and `ReliableUdpState` re-exports. |
| [`src/ws_mio.rs`](src/ws_mio.rs) | `MioWsListener` and `MioWsConn` non-blocking TLS/WebSocket state machine (`WS_MAX_MESSAGE_BYTES = 64 KB`). |
| [`src/webrtc.rs`](src/webrtc.rs) | `WebRtcPeer` sans-I/O wrapper around `str0m` and `candidate_addr` ICE discovery. |
| [`src/quic.rs`](src/quic.rs) | `QuicEngine` and `QuicEvent` sans-I/O QUIC/datagram server powered by `quinn-proto`. |
| [`src/tls.rs`](src/tls.rs) | `ServerStream` and `load_tls` using `rustls`. |
| [`src/error.rs`](src/error.rs) | `NetError` transport error variants. |

---

## Testing

```bash
cargo test -p engine-net
```
Includes `loom`, `shuttle`, `proptest`, and `turmoil` network simulation tests.
