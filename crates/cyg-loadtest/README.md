# `cyg-loadtest`

Multi-transport load generator and stress-testing CLI targeting UDP, WebSocket, QUIC, and WebRTC endpoints with simulated bots and latency/throughput reporting.

---

## Architecture & Purpose

`cyg-loadtest` spins up concurrent simulated game clients against a running `cyg-server` instance to benchmark connection churn, input throughput, broadcast fanout, and transport stability.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/main.rs`](src/main.rs) | CLI entrypoint dispatching across `Transport::{Udp, Ws, Quic, Webrtc, All}` and `Mode::{Bot, Udp}`. |
| [`src/cli.rs`](src/cli.rs) | `clap` CLI arguments (`Args`, `Mode`, `Transport`). |
| [`src/bot.rs`](src/bot.rs) | Full simulated bot clients using `cyg-client`. |
| [`src/udp.rs`](src/udp.rs) | High-rate raw/framed UDP load generator. |
| [`src/ws.rs`](src/ws.rs) | WebSocket load generator. |
| [`src/report.rs`](src/report.rs) | Aggregated throughput, RTT, and packet loss reporting. |

---

## Usage

```bash
cargo run --release -p cyg-loadtest -- --help
```
