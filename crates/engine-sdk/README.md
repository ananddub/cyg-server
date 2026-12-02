# `engine-sdk`

Guest-side CYG game SDK for authoring authoritative Core WASM rooms (`Rust -> wasm32-unknown-unknown`) with native test stubs for fast `cargo test` execution.

---

## Architecture & Purpose

`engine-sdk` gives game developers an ergonomic Rust API inside WASM rooms while keeping wire overhead minimal (`bytemuck`, `postcard`):
- **Room Lifecycle (`room.rs`, `macros.rs`):** `GameRoom` trait and FFI export macros bridging guest callbacks (`on_create`, `on_join`, `on_tick`, `on_input`, `on_leave`) to the host.
- **Typed Contexts (`ctx/`):** Ergonomic handles (`RoomContext`, `Physics2dCtx`, `Physics3dCtx`, `Spatial2dCtx`, `Spatial3dCtx`, `NavCtx`, `NetCtx`, `VoiceCtx`).
- **Built-in Room Plugins (`plugins/`):** Ready-to-use `LobbyRoom`, `QueueRoom`, `RelayRoom`, and composable `PluginSet`.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting `GameRoom`, contexts, plugins, ABI, state trackers, and `postcard`/`serde`. |
| [`src/abi.rs`](src/abi.rs) | Raw `wasm32` `env` extern imports (`host_abi_version`, `host_physics_raycast`, `host_physics3d_raycast`, `host_room_id` resize-retry) + native host stubs. |
| [`src/room.rs`](src/room.rs) | `GameRoom` trait definition for guest rooms. |
| [`../engine-sdk-macros/`](../engine-sdk-macros/) | `venial`-based proc-macros (`#[derive(StateSync)]`, `#[derive(AutoSync)]`, `#[game_room]` with `WASM_ABI_VERSION` check in `on_create`). |
| [`src/state.rs`](src/state.rs) | Deterministic FNV-1a hash `field_id`, lock-free `register_schema`, `f32` `to_bits()` `NaN` diff guard, `HashSet`-backed `MapTracker`, `SplitPatch`, `EntityBinder` (`#[derive(AutoSync)]` gives each `#[sync]` map its own `ENTITY_SPAN` id block and each `StateTracker` an id after the last block). |
| [`src/envelope.rs`](src/envelope.rs) | `Envelope`, `encode_state`, `encode_state_timed`, `encode_message`, `decode_envelope`. |
| [`src/ctx/`](src/ctx/mod.rs) | Submodules `room.rs`, `net.rs`, `physics.rs`, `spatial.rs`, `nav.rs`, `voice.rs`. |
| [`src/plugins/`](src/plugins/mod.rs) | `core.rs` (`RoomPlugin`, `PluginSet`), `lobby.rs`, `queue.rs`, `relay.rs`. |

---

## Testing

```bash
cargo test -p engine-sdk
cargo test -p engine-sdk --test bolero_fuzz
```

## Client input framing

A client input travels as `OPCODE_INPUT` frame body `[0x0A (tag::INPUT)][input bytes]`; a named message as `[0x02][len u16][type][payload]`. The exported `on_input` strips the `0x0A` tag before calling `GameRoom::on_input`, so a typed input variant at index 2 (first byte `0x02`) is no longer read as a message. Untagged bytes (server-side callers) are passed through unchanged. Covered by `engine-wasm` `input_variant_tests`.
