# `engine-webrtc-protocol`

Zero-copy `bytemuck` wire framing, MTU fragmentation, RFC 9002 / Gaffer AIMD congestion control, sub-byte fractional bitstream packing, reliable-ordered ARQ, quantization, and ChaCha20-Poly1305 encrypted UDP envelopes.

---

## Architecture & Purpose

`engine-webrtc-protocol` is a shared, `wasm32`-compatible protocol crate used by both `cyg-client` and `engine-net` / `engine-server`:
- **Framing (`frames.rs`):** Zero-copy `FrameHeader`, `AckFrame` (32-bit SACK bitmask), `ChecksumFrame`, and sequence wraparound math (`is_newer_seq`).
- **Reliable ARQ & AIMD Congestion Control (`reliable.rs`, `congestion.rs`):** Sliding send window (`SEND_WINDOW = 32`), `ReorderBuffer`, and `AimdController` implementing RFC 9002 Slow Start / Congestion Avoidance / Recovery plus Gaffer RTT spike early bufferbloat backoff.
- **Fractional Bitstream (`bitstream.rs`):** `BitWriter` & `BitReader` using a 64-bit scratch accumulator for arbitrary 1..=64-bit packing, signed two's complement, and bounded `f32`/`Vec3` quantization (42 bits per 3D vector).
- **Fragmentation (`fragment.rs`):** MTU (`1200` byte) payload chunking with TTL expiry (`FRAGMENT_TTL_MS = 2000`) and bounded reassembly (`FragmentAssembler`).
- **Encrypted UDP (`secure.rs`, feature `secure`):** `HELLO`/`WELCOME`/`DATA` handshake and ChaCha20-Poly1305 AEAD + HKDF session keys + 128-packet anti-replay window.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root exporting framing, ARQ, AIMD, bitstream, fragment, quantize, and optional `schema`/`secure`. |
| [`src/frames.rs`](src/frames.rs) | `FrameHeader`, `AckFrame`, `ChecksumFrame`, `Opcode`, `FrameFlags`, `MAX_FRAME` (`1200`). |
| [`src/reliable.rs`](src/reliable.rs) | `ReliableUdpState`, `ReorderBuffer`, `encode_ack`, `encode_close`, `CLOCK_NONCE`, `HEARTBEAT_NONCE`. |
| [`src/congestion.rs`](src/congestion.rs) | `AimdController`, `AimdConfig`, `CongestionState`, `CongestionReason`. |
| [`src/bitstream.rs`](src/bitstream.rs) | `BitWriter`, `BitReader` for sub-byte packing and quantized `f32`/`Vec3`. |
| [`src/fragment.rs`](src/fragment.rs) | `FragmentAssembler`, `DeltaFragHeader`, `fragment_frames`, `fragment_payload`. |
| [`src/command.rs`](src/command.rs) | Redundant numbered player command encoding (`encode_commands`, `decode_commands`). |
| [`src/quantize.rs`](src/quantize.rs) | Fixed-point `f32 <-> i16` helpers (`quantize_len`, `quantize_angle`). |
| [`src/secure.rs`](src/secure.rs) | Encrypted raw UDP handshake, seat tickets, and ChaCha20-Poly1305 framing. |
| [`src/state.rs`](src/state.rs) | Wire tag, op, and field-kind constants (`tag::*`, `op::*`, `kind::*`). |
| [`src/error.rs`](src/error.rs) | `ProtocolError` decoding/framing error variants. |

---

## Testing

```bash
cargo test -p engine-webrtc-protocol --all-features
```
Includes `proptest` fuzzing for bitstream roundtrips, AIMD bounds, frame decoding, and out-of-order fragmentation.

## `tag::INPUT` (client to server)

`tag::INPUT = 0x0A` prefixes the body of a client `Opcode::Input` frame: `[0x0A][input bytes]`. `tag::MESSAGE = 0x02` marks a named message on the same opcode. The guest `on_input` export dispatches on this first byte.
