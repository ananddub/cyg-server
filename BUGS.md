# Cyg-Server Bug Registry

> Every bug found, its root-cause, and its fix — with a pointer to the test that proves it.

---

## How to read this file

Each entry follows this pattern:

| Field | Meaning |
|---|---|
| **Symptom** | What breaks in production / what an attacker sees |
| **Root cause** | Exact code line(s) responsible |
| **Fix** | What was changed and why |
| **Test** | Rust test that proves it (green = fixed) |

---

## P0 — Crash / Remote-Abort Bugs

---

### BUG-1 — Fragment Index Out-of-Bounds Panic

**Crate:** `engine-webrtc-protocol` · **File:** `fragment.rs`

**Symptom:** Attacker sends 2 UDP packets for the same `msg_id`:
- Packet 1: `frag_count = 2` → assembler allocates `parts: vec![None; 2]`
- Packet 2: same `msg_id`, `frag_count = 4`, `frag_idx = 3`  
Server panics → with `panic="abort"`, entire process killed instantly.

**Root cause:**
```rust
// BUGGY — entry.parts was sized from the FIRST packet
let slot = &mut entry.parts[hdr.frag_idx as usize]; // 💥 OOB on 3 when len==2
```

**Fix:** Reject any packet where `hdr.frag_count != entry.parts.len()`:
```rust
if hdr.frag_count as usize != entry.parts.len() {
    return Err(ProtocolError::InvalidFragment { .. });
}
```

**Test:** `bug1_fragment_mismatched_frag_count_returns_err_not_panic`

---

### BUG-2 — 4 GB Memory Allocation (OOM/Kill)

**Crate:** `engine-webrtc-protocol` · **File:** `fragment.rs`

**Symptom:** Attacker sends 2 small UDP packets with wire field `total_len = u32::MAX` (4 GB).
Server calls `BytesMut::with_capacity(4_294_967_295)` → Linux OOM-Killer kills process.
Attack cost: ~200 bytes of UDP traffic.

**Root cause:**
```rust
// BUGGY — total_len is from UNTRUSTED wire, never validated
let mut out = BytesMut::with_capacity(completed.total_len); // could be 4 GB!
```

**Fix:** Cap at max valid size (`MAX_FRAGMENTS * MAX_FRAG_BODY` ≈ 76 KB):
```rust
const MAX_REASSEMBLED: usize = MAX_FRAGMENTS as usize * MAX_FRAG_BODY;
if hdr.total_len as usize > MAX_REASSEMBLED {
    return Err(ProtocolError::InvalidFragment { .. });
}
```

**Test:** `bug2_malicious_total_len_does_not_allocate_4gb`

---

### BUG-3 — bytemuck Misaligned Panic (UB / Abort)

**Crate:** `engine-webrtc-protocol` · **Files:** `frames.rs`, `fragment.rs`

**Symptom:** UDP `recvmmsg` returns `&[u8]` with no alignment guarantee.
`bytemuck::from_bytes` casts a reference requiring 4-byte alignment → misaligned → **panic / UB**.

**Root cause:**
```rust
// BUGGY — assumes wire bytes are aligned
let hdr: FrameHeader = *bytemuck::from_bytes(&bytes[..FrameHeader::SIZE]);
let ack: &AckFrame    =  bytemuck::from_bytes(&bytes[..AckFrame::SIZE]);
```

**Fix:** Use `pod_read_unaligned` which copies bytes safely:
```rust
let hdr: FrameHeader = bytemuck::pod_read_unaligned(&bytes[..FrameHeader::SIZE]);
let ack: AckFrame     = bytemuck::pod_read_unaligned(&bytes[..AckFrame::SIZE]);
```

**Tests:** `bug3_decode_frame_on_unaligned_slice_does_not_panic`,
`bug3_ack_frame_from_bytes_on_unaligned_slice_does_not_panic`,
`bug3_checksum_frame_from_bytes_on_unaligned_slice_does_not_panic`,
`bug3_fragment_header_on_unaligned_slice_does_not_panic`

---

## P1 — Correctness / Security Bugs

---

### BUG-4 — UDP PeerId Collision (Session Hijack)

**Crate:** `engine-server` · **File:** `net/udp.rs`

**Symptom:** Two clients on different IPs but the same ephemeral port both get
`PeerId = "udp_5555"` → one silently steals the other's game session.

**Root cause:**
```rust
// BUGGY — port only, no IP
let id = PeerId::from(format!("udp_{}", remote.port()));
```

**Fix:** Include full socket address:
```rust
let id = PeerId::from(format!("udp_{}", remote)); // "udp_1.2.3.4:5555"
```

**Tests:** `bug4_udp_peer_id_uses_full_socket_addr_not_port_only`,
`bug4_live_udp_distinct_addrs_give_distinct_peer_ids`

---

### BUG-6 — Seat Double-Count (Wrong `connected` Counter)

**Crate:** `engine-manager` · **File:** `rooms.rs`

**Symptom:** 1 player joins → `connected` = 2 (not 1). Room appears full after just 1 player.

**Root cause:**
```rust
// BUGGY — consume_seat_ticket calls join_peer (increment 1)
// then sim's BindPeer also calls join_peer (increment 2)
pub fn consume_seat_ticket(..) {
    self.join_peer(&ticket.room_id, now_ms)?; // ← extra increment!
    Ok(ticket.room_id)
}
```

**Fix:** `consume_seat_ticket` only releases the reserved_seats slot:
```rust
// FIXED — only decrement reserved_seats; sim BindPeer is sole connected incrementer
entry.reserved_seats = entry.reserved_seats.saturating_sub(1);
Ok(ticket.room_id)
```

**Test:** `bug6_consume_seat_ticket_does_not_double_increment_connected`

---

### BUG-7 — Predictable Seat Tokens (Session Forgery)

**Crate:** `engine-manager` · **File:** `rooms.rs`

**Symptom:** Token format `seat-{seq}-{now_ms}` is trivially guessable.
Attacker who observes one token can predict the next and join without authorization.

**Root cause:**
```rust
// BUGGY — purely sequential + timestamp
let token = format!("seat-{seq}-{now_ms}");
```

**Fix:** splitmix64 hash → unpredictable 64-bit output, zero new crates:
```rust
let mut z = seq ^ now_ms.wrapping_mul(0x9e3779b97f4a7c15);
z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
z ^= z >> 31;
let token = format!("seat-{z:016x}");
```

**Test:** `bug7_seat_tokens_are_not_sequential`

---

### BUG-11 — Voice JoinRoom Resets Player Position

**Crate:** `engine-voice` + `engine-server` · **Files:** `room.rs`, `net/voice.rs`

**Symptom:** Player sets position (5m), disconnects, rejoins → position reset to origin (0,0,0).
3D proximity voice broken; players hear inaudible people.

**Root cause:**
```rust
// BUGGY — always overwrites spatial position, even for existing peers
pub fn join(&mut self, peer, pos: Vec3) {
    let id = get_or_create_id(peer);
    self.spatial.upsert(id, pos); // ← clobbers existing position!
}
```

**Fix:** Return early if peer already exists:
```rust
// FIXED — existing peers keep their position
if self.peer_to_id.contains_key(&peer) {
    return; // position updated via update_position only
}
```

**Test:** `bug11_join_rejoin_does_not_reset_position`

---

### BUG-12 — SetPosition Dropped Before JoinRoom (Race Condition)

**Crate:** `engine-server` · **File:** `net/voice.rs`

**Symptom:** `SetPosition` arrives on bus before `JoinRoom` → position silently dropped.
Player appears at origin; voice proximity wrong. Root cause of failing `live_mio_udp_3d_spatial_voice_routing`.

**Root cause:**
```rust
// BUGGY — no buffer; SetPosition without join → lost forever
VoiceCommand::SetPosition { peer_id, pos } => {
    if joined { vr.update_position(..) }
    // else: pos dropped silently!
}
```

**Fix:** Buffer in `pending_positions`; apply on `JoinRoom`:
```rust
// FIXED
VoiceCommand::SetPosition { peer_id, pos } => {
    if joined { vr.update_position(..) }
    else { self.pending_positions.insert(peer_id, pos); }
}
VoiceCommand::JoinRoom { peer_id, room } => {
    let pos = self.pending_positions.remove(&peer_id).unwrap_or(Vec3::ZERO);
    vr.join(peer_id, pos);
}
```

**Test:** `live_mio_udp_3d_spatial_voice_routing` (was red, now green)

---

### BUG-13 — Reaper Kills Occupied Rooms on Lifetime Expiry

**Crate:** `engine-manager` · **File:** `rooms.rs`

**Symptom:** Room with `room_max_seconds` config → reaper forcibly terminates active game sessions
when the clock expires, regardless of `connected > 0`.

**Root cause:**
```rust
// BUGGY — lifetime check ignores occupancy
let expired_lifetime = max_life_ms > 0 && now_ms - r.created_ms >= max_life_ms;
if expired_lifetime || expired_idle { to_remove.push(..) } // kills occupied room!
```

**Fix:** Reap on lifetime only when room is empty:
```rust
// FIXED — guard with empty check
let empty = r.connected == 0 && r.reserved_seats == 0;
let expired_lifetime = empty && max_life_ms > 0 && now_ms - r.created_ms >= max_life_ms;
```

**Test:** `bug13_reap_idle_must_not_reap_occupied_room_on_lifetime_expiry`

---

### BUG-14 — `max_rooms` TOCTOU Race Condition

**Crate:** `engine-manager` · **File:** `rooms.rs`

**Symptom:** 16 threads call `create_room` simultaneously with `max_rooms = 1` →
all pass the check at the same time → 12+ rooms created. Room limits bypassed.

**Root cause:**
```rust
// BUGGY — load → check → insert is NOT atomic
if self.count.load(Ordering::Relaxed) >= self.max_rooms { return Err(..) }
// 16 threads all pass this check simultaneously, then all insert
self.rooms.insert_sync(id, meta);
self.count.fetch_add(1, Ordering::Relaxed);
```

**Fix:** Atomic `fetch_update` CAS to atomically reserve the slot:
```rust
// FIXED — slot reserved atomically before insert
self.count
    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
        if c >= self.max_rooms as usize { None } else { Some(c + 1) }
    })
    .map_err(|_| ManagerError::MaxRoomsReached(..))?;
```

**Test:** `bug14_concurrent_create_room_never_exceeds_max_rooms` (20 rounds × 16 threads)

---

### BUG-15 — Input Fallback Swallows Any Opcode as Movement Input

**Crate:** `engine-server` · **File:** `net/pump.rs`

**Symptom:** Client sends `Opcode::Event` or `Opcode::Ack` frame →
server treats it as game movement input → corrupts simulation.

**Root cause:**
```rust
// BUGGY — _ => {} falls through to raw input path!
match hdr.opcode() {
    Ok(Opcode::Input) => { /* handle */ return; }
    Ok(Opcode::Voice) => { /* handle */ return; }
    _ => {} // ← falls through!
}
bus.inputs.push(InputMsg { .. raw .. }); // Event/Ack injected as movement!
```

**Fix:** Discard all other opcodes:
```rust
_ => return, // Not Input/Voice → not game input → drop
```

**Test:** `bug15_decoded_message_frame_is_not_injected_as_movement_input`

---

### BUG-16 — Unauthenticated Peer Injects Into Server Signaling Sink

**Crate:** `engine-signaling` · **File:** `hub.rs`

**Symptom:** Any WebSocket client can call `send_to("server", Offer { from: "ghost" })`.
`"ghost"` was never registered. Server sink receives spoofed Offer → may respond,
leaking SDP/ICE to attacker.

**Root cause:**
```rust
// BUGGY — no identity check before forwarding to server sink
if target == "server" {
    let _ = sink.send(msg); // from anyone, unverified!
    return Ok(());
}
```

**Fix:** Verify `from` peer is registered:
```rust
// FIXED — reject unregistered senders
if !self.peers.contains_async(sender).await {
    return Err(SignalError::PeerNotFound(..));
}
```

**Test:** `bug16_unregistered_sender_cannot_inject_into_server_sink`

---

### BUG-17 — WASM Snapshot Saves Only Room ID, Not Guest Memory

**Crate:** `engine-wasm` · **File:** `room.rs`

**Symptom:** `snapshot_memory()` returns 6 bytes (room_id string).
On hibernation + wake, all entity state (positions, scores, counters) is lost.
Only the room name is preserved.

**Root cause:**
```rust
// BUGGY — saves room_id string, not Wasm linear memory
pub fn snapshot_memory(&self) -> Vec<u8> {
    lz4_flex::compress_prepend_size(self.store.data().room_id.as_bytes())
}
```

**Fix:** Compress actual Wasm linear memory (up to 64 KB):
```rust
// FIXED
pub fn snapshot_memory(&self) -> Vec<u8> {
    lz4_flex::compress_prepend_size(self.memory.data(&self.store))
}
```

**Test:** `bug17_snapshot_captures_guest_memory_not_only_room_id`

---

### BUG-18 — NaN/Inf Position Corrupts Spatial KD-Tree

**Crate:** `engine-spatial` · **File:** `index.rs`

**Symptom:** Game script or attacker sends position `[NaN, NaN, NaN]`.
KD-tree stores it → future queries may panic, never terminate, or return wrong entities.

**Root cause:**
```rust
// BUGGY — NaN inserted into KD-tree directly
pub fn upsert(&mut self, entity_id: u32, pos: [f64; K]) {
    self.tree.add(&pos, entity_id); // pos could be NaN/Inf
}
```

**Fix:** Silently discard non-finite positions:
```rust
// FIXED
pub fn upsert(&mut self, entity_id: u32, pos: [f64; K]) {
    if !pos.iter().all(|v| v.is_finite()) { return; }
    ..
}
```

**Test:** `bug18_nan_position_must_not_corrupt_spatial_index`

---

### BUG-20 — Reliable Delta Silently Dropped on Full Bus Queue

**Crate:** `engine-bus` · **Files:** `channel.rs`, `implement.rs`

**Symptom:** Bounded `deltas` channel fills up. Callers use `try_send` and swallow `Err(Full)`.
Reliable frames (marked `FrameKind::Reliable`) are silently lost.
Client sees state desync, missing entities, corrupted game state.

**Root cause:**
```rust
// BUGGY — bounded channel can fill → Err(Full) → caller ignores
deltas: Channel::new(delta_cap), // bounded!
// Caller:
let _ = bus.deltas.tx.try_send(frame); // silently dropped if full!
```

**Fix:** Make `deltas` unbounded → reliable frames always enqueue:
```rust
// channel.rs — added unbounded constructor
pub fn unbounded() -> Self {
    let (tx, rx) = crossbeam_channel::unbounded();
    Self { tx, rx }
}
// implement.rs — FIXED
deltas: Channel::unbounded(),
```

**Test:** `bug20_reliable_delta_must_not_be_silently_dropped_when_bus_full`

---

## Summary Table

| ID | Severity | Crate | One-Line Symptom | Fixed |
|---|---|---|---|---|
| BUG-1 | 🔴 P0 Crash | engine-webrtc-protocol | Fragment frag_idx OOB → process abort | ✅ |
| BUG-2 | 🔴 P0 Crash | engine-webrtc-protocol | total_len = 4 GB → OOM kill | ✅ |
| BUG-3 | 🔴 P0 UB | engine-webrtc-protocol | bytemuck misalign → panic | ✅ |
| BUG-4 | 🟠 P1 Security | engine-server | Port-only PeerId → session hijack | ✅ |
| BUG-6 | 🟡 P1 Logic | engine-manager | Double join_peer → wrong connected count | ✅ |
| BUG-7 | 🟠 P1 Security | engine-manager | Sequential seat tokens → forgeable | ✅ |
| BUG-11 | 🟡 P1 Logic | engine-voice | JoinRoom overwrites voice position | ✅ |
| BUG-12 | 🟡 P1 Race | engine-server | SetPosition dropped before JoinRoom | ✅ |
| BUG-13 | 🟡 P1 Logic | engine-manager | Reaper kills rooms with active players | ✅ |
| BUG-14 | 🟠 P1 Race | engine-manager | TOCTOU → max_rooms bypass under load | ✅ |
| BUG-15 | 🟡 P1 Logic | engine-server | Opcode::Event injected as movement input | ✅ |
| BUG-16 | 🟠 P1 Security | engine-signaling | Unauthenticated peer injects into signaling | ✅ |
| BUG-17 | 🟡 P1 Logic | engine-wasm | Snapshot saves room_id not Wasm memory | ✅ |
| BUG-18 | 🟡 P1 Stability | engine-spatial | NaN position corrupts KD-tree | ✅ |
| BUG-20 | 🟠 P1 Reliability | engine-bus | Reliable frames silently dropped | ✅ |

---

## Run All Bug Tests

```bash
# All tests
cargo test --workspace

# Only "bug*" tests (prefix filter)
cargo test --workspace -- bug

# Per crate
cargo test -p engine-webrtc-protocol
cargo test -p engine-manager
cargo test -p engine-spatial
cargo test -p engine-signaling
cargo test -p engine-wasm
cargo test -p engine-bus
cargo test -p engine-server
cargo test -p engine-voice
```

---

## Additional Solved Issues & Hardened Guarantees (2026-11-26)

| ID / Area | Severity | Crate | Symptom & Resolution | Status |
|---|---|---|---|---|
| BUG-19 | 🟡 P1 Stability | `engine-physics` | Non-finite velocity (`NaN`/`Inf`) could poison body positions -> guarded & verified (`bug19_non_finite_velocity_must_not_poison_body_position` + `proptest`) | ✅ |
| BUG-22 | 🟠 P1 Memory Leak | `engine-net` | Un-acked reliable UDP packets stayed in-flight forever -> capped by `max_retries` (`adversarial_reliable_udp_retransmit_cap_frees_inflight_slot` + `turmoil_udp_retransmit_cap_frees_slot_on_permanent_partition`) | ✅ |
| Deprecated Atomic API | 🟢 Cleanliness | `engine-manager` | `AtomicUsize::fetch_update` deprecated warning in `rooms.rs:116` -> updated to `try_update` | ✅ |
| TCP Stream Framing (Signaling) | 🟠 P1 Reliability | `engine-signaling` | Unframed JSON reads split under `turmoil` 80ms jitter -> length-prefixed framing + 6 `turmoil` chaos tests | ✅ |
| `step_fixed` Spiral-of-Death | 🟢 Verified | `engine-physics` | `proptest` confirmed `step_fixed` caps substeps on extreme `elapsed/dt` while keeping accumulator finite | ✅ |
| Seat Ticket -> Join Window | 🟡 Observed Race | `engine-manager` | `shuttle` showed `consume_seat_ticket` frees `reserved_seats` before `join_peer` increments `connected`; `join_peer` enforces final `max_clients` cap | ✅ |
| AS Test Temp-File Race | 🟢 Test Infra | `engine-wasm` | Parallel `asc` test runs share `/tmp/cyg_multi_room_plugin_test.*`; `cargo test -p engine-wasm -- --test-threads=1` passes 18/18 | ⚠️ Known Test Infra |

### Verification Commands (234 Tests Passing)
```bash
cargo test --workspace -- --test-threads=1   # Full workspace (18/18 engine-wasm)
cargo test --workspace -- turmoil            # Deterministic network chaos tests
cargo test --workspace -- proptest           # Property-based invariant tests
cargo test --workspace -- shuttle            # Randomized concurrency tests
cargo test --workspace -- loom               # Exhaustive atomic/lock model checks
```

---

## Code review fixes (2026-11-27)

Found by reading the source, then fixed with regression tests. Test names are in
the `review_tests` module of the crate unless noted.

| ID | Crate | Symptom and fix | Test |
|---|---|---|---|
| R1 | cyg-client, protocol | ACK layouts differed, so neither side understood the other. One shared ARQ and ACK codec | `reliable_acks_work_in_both_directions` |
| R2 | cyg-client, protocol, server | Fragmented messages never reassembled; fragments shared one sequence. Per-fragment sequences, 32-packet send window, client reassembly | `large_reliable_messages_survive_fragmentation_and_loss`, `more_fragments_than_the_ack_window_are_all_delivered` |
| R3 | engine-bus, server | Inputs cut or padded to 20 bytes. Variable length, capped at 16 KiB | `long_named_messages_arrive_unaltered` |
| R4 | web SDK | `joinOrCreate` dropped room path and seat token | `cyg.test.mjs` |
| R5 | AS SDK | Transform imported from one developer's home directory | `assemblyscript_room_survives_sustained_input` (compiles through it) |
| R6 | AS SDK | Rooms ran out of memory (after 1,654 inputs in a 2 MiB guest). Reused input buffer, `incremental` runtime | `assemblyscript_room_survives_sustained_input` |
| R7 | wasm, SDKs | No join snapshot; lost unreliable fields never resent; Rust SDK format undecodable; colliding field ids | `late_joiner_receives_current_state`, `unchanged_unreliable_fields_are_repeated_periodically`, `rust_state_patches_decode_in_cyg_client`, `transform_gives_every_synced_field_a_unique_registered_id` |
| R8 | engine-net | QUIC had no timers, flush, stream accept or close | `quic_handshake_streams_and_close_work`, `quic_message_split_across_packets_is_delivered_once` |
| R9 | server | Seat tickets optional everywhere. `require_seat_ticket` flag (default off) and `Join` frame | `required_tickets_gate_raw_udp`, `required_tickets_gate_websockets` |
| R10 | signaling, server | Spoofed `from` and chosen peer ids could take over sessions | `sender_identity_is_tied_to_the_socket`, `webrtc_offer_cannot_take_over_another_transport_peer` |
| R11 | engine-manager | Seat tokens still predictable (BUG-7 was incomplete). 128-bit OS random | `seat_tokens_are_128_bit_random` |
| R12 | server | Network thread blocked 25 ms per new peer | `network_thread_never_waits_for_the_simulation` |
| R13 | server | Slow binds created ghost players and disconnected ticket holders | `slow_bind_requests_one_seat_and_keeps_early_inputs`, `ticketed_websocket_survives_a_low_tick_rate`, `repeated_bind_returns_the_same_seat` |
| R14 | several | Unbounded peers, messages, queues, rooms, voice (BUG-20 made the delta queue unbounded) | `connection_limit_is_enforced`, `oversized_websocket_message_closes_the_connection`, `delta_queue_sheds_load_instead_of_growing_forever`, `voice_frames_are_rate_limited_per_peer` |
| R15 | engine-wasm | Guest could force huge host allocations | `guest_cannot_make_the_host_allocate_beyond_its_memory`, `outbound_queue_is_bounded_per_tick` |
| R16 | server | Voice packets carried player IP addresses | `live_mio_udp_3d_spatial_voice_routing` |
| R17 | server | Reconnect leaked seats and could not work over WebSocket | `seat_token_resumes_a_held_seat_from_a_new_connection`, `held_seat_is_not_leaked_by_a_bind_to_another_room` |
| R18 | server | Rooms could kick or message other rooms' players; kicked peers stayed connected | `rooms_cannot_kick_or_message_players_of_other_rooms`, `kicked_players_are_disconnected_by_the_network` |
| R19 | engine-manager | Walk-ins consumed reservations and bypassed locks | `walk_ins_cannot_take_or_bypass_a_reservation` |
| R20 | server | WASM spawned beyond the room limit; trapping rooms kept running | `no_logic_is_spawned_beyond_the_room_limit`, `repeatedly_trapping_room_is_destroyed` |
| R21 | engine-wasm | Physics ignored `dt`; positions unreadable | `physics_step_honours_dt_and_positions_are_readable` |
| R22 | cyg-client | Events lost on bursts or small buffers; timed payload misread as a frame | `events_are_not_lost_in_a_burst`, `ffi_keeps_the_event_when_a_buffer_is_too_small` |
| R23 | engine-sdk | Did not compile for `wasm32`; no `on_drop` / `on_reconnect` | `rust_guest_builds_and_can_hold_a_seat`, `export_macro_provides_drop_and_reconnect_hooks` |
| R24 | server | Lobby long-poll missed events; no tick metrics; bad bind address became localhost; no SIGTERM | `matchmaking_limits_creation_replays_lobby_events_and_exports_ticks`, `invalid_bind_addresses_are_rejected` (SIGTERM checked by hand) |
| R25 | engine-spatial | More than 32 entities at one position were silently unindexed | `many_entities_at_one_position_stay_queryable` |
| R26 | engine-net | Wildcard bind produced no WebRTC candidate | `webrtc_answer_on_wildcard_bind_reports_candidates` |

### Known limits

- With `require_seat_ticket` off, spoofed UDP addresses can still fill rooms.
- The server receives client inputs exactly once but not necessarily in send order.
- A raw UDP client must acknowledge reliable frames, or it is disconnected after about 6 seconds.
- There are no per-address limits and signaling has no authentication: one host can still use up the connection limit.
- All rooms share one simulation thread, and one guest call may run up to the watchdog budget.
- Many configuration settings are still unused (transports, peer idle, seat TTL, quotas, drain grace, persistent rooms, patch rate, per-room tick rate).
- Breaking changes: seat token format, `cyg-client` wire behaviour, voice sender id, signaling rejects foreign `from`, Rust `StateSync` trait, `join_peer` no longer consumes reservations.

---

## Matchmaking, auth, state and SDK features (2026-11-27)

Room types with instances, `filter_by` / `sort_by`, `joinById`, CORS, join options,
JWT with `onAuth`, nested schema / map / array sync, per-client views, web SDK
parity, working queue and lobby, and a signed backend webhook. Usage is in the
README. Tests: `sync_tests`, `feature_tests` and `sdk/client/web/e2e.test.mjs`.

Behaviour changes:

- `create` always makes a new room (was `409`); `joinOrCreate` makes another when full.
- `join` takes a room **type**; use `joinById` for an id.
- Synced field flags, collection operations and the `SYNC_END`, `JOINED` and `PONG`
  messages require the new client core and SDK.
- `asconfig.json` no longer lists `example.ts`; name the entry file when compiling.

Not covered: Unity / Godot / other engine SDKs, matchmaking from the native client,
rank-based queueing, state views for the Rust guest SDK, schema field types beyond
32-bit numbers, and webhook retries. The web SDK rebuilds its views on every state
packet, which will matter for very large states.

## Web SDK state updates (2026-11-27)

- The SDK re-read the whole state on every packet (about 15 ms per update with 8,000
  entities in a browser). The client core now reports changes. Tests:
  `batches_keep_a_mirror_identical_to_the_core`.
- A listener added inside `onAdd` heard the same nested element twice. Test:
  "listeners added inside onAdd hear each element once".
- A reference is now reported only while its target exists, so a map has no key
  whose value has not arrived.

## Client session and matchmaking in the core (2026-11-27)

- `core.rs` and `ffi.rs` of `cyg-client` are split into modules; `build.rs` reads
  every file in `src/ffi`.
- Join timeout, close handling, retry pauses and frames held while reconnecting
  moved from `cyg.js` into the core's `session`; matchmaking paths and seat
  addresses into `matchmake`. Tests: `session_tests`, `matchmake_tests`,
  `connection.test.mjs`.
- Calling `leave()` while reconnecting never reported `onLeave`. Tests: "leaving
  while waiting to reconnect...", "leaving during an attempt...".
- An `onDrop` listener that threw stopped reconnection. Test: "a listener that
  throws does not stop reconnection".
- `reconnect()` on a connected room now closes the old connection first.
- Breaking: `seatWsUrl` needs `await loadCygWasm()` first.
- The web module grew from 125 KB to 147 KB (46 KB to 55 KB gzipped).
- Not done: the native UDP client does not use the session; C# bindings are
  generated but untested.

## Native UDP session (2026-11-27)

- `join_udp` / `cyg_client_join_udp`: the session drives the UDP transport, with
  heartbeats, reconnection from a new socket and a consented leave. Tests:
  `udp_session_tests`.
- Raw UDP clients were never told that they had been removed or refused. The
  server now sends a close notice. Tests: "a_kicked_player_is_told...",
  "a_refused_join_fails...", "a_server_shutting_down_tells_its_players".
- Without required seat tickets, a late acknowledgement, ping or leave from a
  closed connection created a new player. Test:
  `leftover_packets_do_not_seat_anyone`.
- A raw UDP peer that sends pings is dropped after 10 s of silence.
- Matchmaking reservations include `udpPort`. Test:
  `a_reservation_names_the_udp_port`.
- `cyg_client_leave` after `cyg_client_join_udp` now ends the session and reports
  `Left`.
- Limits: UDP is unencrypted, so tokens and close notices can be read or forged on
  the path; if no heartbeat reached the server before a loss, it takes about 6 to
  30 s to drop the old connection; tested over loopback and a local relay on macOS
  only; C# bindings are untested.

## Native WebSocket session and idle clients (2026-11-27)

- `join_ws` / `cyg_client_join_ws` (`ws` feature): the same session as over UDP.
  Connecting runs on its own thread. Tests: `ws_session_tests`.
- A WebSocket client that sent nothing for 30 s, such as an idle browser tab, was
  disconnected although it was reachable. The server now pings quiet WebSocket
  peers. Tests: "a_quiet_websocket_client_that_answers_pings_stays_connected" and
  "a_websocket_client_that_stopped_responding_is_dropped".
- Any single ping shortened a UDP peer's idle limit to 10 s (introduced with the
  UDP session). Only automatic heartbeats do now. Test:
  `a_single_ping_does_not_shorten_the_idle_limit`.
- WebSocket peers are told `1001` when the server shuts down.
- Limits: no `wss://`; tested over loopback and a local relay on macOS only; C#
  bindings are untested.

## Lag compensation for WebSocket clients (2026-11-27)

- The round trip was measured only for raw UDP, so `sampleForClient` rewound
  nothing for web and native WebSocket clients. The server now times a ping to
  each WebSocket peer every second and ignores pongs it did not ask for. Tests:
  "a_websocket_players_view_is_rewound_by_their_round_trip",
  "unrequested_pongs_measure_nothing", and the web scenario "the room knows each
  web client's round trip".
- Not done: WebRTC and QUIC peers are still unmeasured; interpolation delay is
  not added to the rewind; `netcode.rollback.enabled` is still unused.

## Lag compensation on every transport (2026-11-27)

- QUIC and WebRTC peers have a measured round trip. Tests:
  `a_quic_players_round_trip_is_measured`,
  `a_webrtc_players_round_trip_is_measured`.
- Reliable UDP never timed a link slower than its first 50 ms timeout, so every
  packet was sent again and the server's round trip stayed unmeasured. The
  timeout now grows until a packet is timed, up to 1 s (was 250 ms). Test:
  `a_slow_link_is_still_timed_despite_the_short_first_timeout`.
- Many QUIC packets were taken for other protocols and dropped (34 of 60 inputs
  answered), because the server let clients vary the QUIC bit. Test:
  `quic_packets_are_not_taken_for_other_protocols`.
- UDP clients in a quiet room are sampled with a small reliable packet each
  second. If it is lost, later reliable data waits for its retransmission.
- `client.rtt` is now the lowest of the last 8 samples, which ignores waiting for
  the client's frame and short bursts of delayed replies. Tests:
  `a_slow_frame_rate_hardly_adds_to_a_*`,
  `late_replies_raise_the_round_trip_only_when_they_persist`.
- View delay (`interpolation_ms`, `client.viewDelay`) and `max_rewind_ms` are
  new; `history_ticks` defaults to 64 (was 16), so a rewind can now reach 500 ms
  by default instead of about 266 ms. Test:
  `the_view_delay_is_added_and_the_rewind_is_capped`.
- Not prevented: a client that delays every reply is rewound further, up to the
  limit. The client SDKs do not report their view delay on their own.

## Server time and clock sync (2026-11-27)

- New: state payloads end with a `TIME` operation (server tick and monotonic
  milliseconds); pongs to four-byte pings carry the server clock; the client core
  estimates it (`clock`). Exposed in the web SDK and the C interface. Tests:
  `clock_tests`, `a_client_finds_the_server_clock_over_udp_and_websockets`,
  `a_slow_but_even_link_does_not_skew_the_server_clock`,
  `synced_state_says_when_it_is_from`, and the web scenario "the client follows
  the server's clock...".
- An older client module stops at the new operation, after applying the rest, so
  it still works.
- Limits: asymmetric links skew the estimate by half the difference; Rust guest
  state is not stamped; interpolation does not use the stamps yet.

## Snapshot interpolation (2026-11-27)

- New: `interpolation` in the client core, over the state time stamps, for web
  (`room.interpolate`, `room.renderTime`, `room.sample`) and native clients. Tests:
  `interpolation_tests` and the web scenario "a smoothed field moves evenly...".
- Clients that interpolate report their view delay in clock pings, and lag
  compensation uses it up to `rollback.max_view_delay_ms` (default 200). Tests:
  `what_a_udp_player_sees_is_what_the_server_rewinds_to` and the WebSocket one
  (under 1 tick apart with the report, about 8 ticks without it).
- A client can claim up to that limit to be rewound further, within
  `max_rewind_ms`.
- Limits: linear blending only; delays above the server's limit are compensated
  only up to it; a standstill is inferred from the gap between updates, so a long
  burst of packet loss looks like one; older `pushRemoteSnapshot` / `sampleRemote`
  are unchanged and separate.

## Input pipeline (2026-11-27)

- New: numbered commands (`Command` frame, opcode 11) with repeats, a per-player
  server queue, `onCommand` / `on_command`, and `COMMAND_ACK` after the state of
  the tick. Web `room.sendCommand`, `pendingCommands`, `onCommandAck`; C
  `cyg_client_command` and friends. Tests: `command_tests` (client, server queue,
  and end to end over a lossy link), `a_command_is_compensated_for_the_time_it_waited`
  and the web scenario "commands run once each, in order...".
- Limits: the client is not told the server's tick rate; over WebSocket the
  repeats only cost bandwidth; replaying pending commands for prediction is not
  built yet; a lost last command is repeated only by a later one.

## Prediction with the game's movement rule (2026-11-27)

- New: `predictor` in the client core. It captures the server's values when they
  answer all acknowledged commands, replays the pending ones through the
  application's function and eases in corrections. Web `room.predict`; C
  `cyg_client_predict` and friends. Tests: `predictor_tests`,
  `a_native_prediction_holds_under_latency_and_yields_to_the_server`, and the web
  scenario "the player's own moves show at once..." (with 160 ms added).
- Limits: numbers only, one entity; the client's rule must match the room's;
  no smoothing between client ticks; C hosts run the replay themselves and are
  untested; unreliable predicted fields give wrong corrections.

## Area of interest and priority (2026-11-27)

- New: `this.ctx.interest` in AssemblyScript rooms: positioned objects reach only
  nearby players, with a per-player budget for unreliable updates. Tests: the
  interest tests in `sync_tests` and the web scenario "players receive only those
  near them".
- Interpolation judges each field by its own update spacing, so far objects
  updated less often are not taken to be standing still. Test:
  `a_field_updated_less_often_than_others_still_moves_evenly`.
- Docs said `this.rewind` for what is `this.ctx.rewind`.
- Measured (release build, everyone moving, 2000x2000 map, radius 200): at 1000
  players about 22,000 bytes per player per tick without interest, 640 with it, 91
  with a 100 byte budget; the state flush took about 4-5 ms instead of under 0.1.
- Limits: 2D; AssemblyScript only; a view holds at most 4096 nodes and 8192 view
  changes are applied per flush (the rest wait); `aoi.enabled` is unused.

## Hitboxes and rewound rays (2026-11-27)

- New: spheres, boxes and capsules on recorded entities (`engine-core::hitbox`),
  and `raycast`, which tests a ray against every entity where the shooter saw it.
  AssemblyScript `this.ctx.rewind` (`recordPose` / `recordYaw` / `recordAngle`,
  `hitSphere` / `hitBox` / `hitCapsule`, `raycast`); Rust rooms have the matching
  `RoomContext` methods. Needs `[features] rewind = true`.
- Rewind history now treats an entity as absent before its first and after its
  last record (2.5 ticks of slack), replaces a second record of one tick, and
  ignores non-finite poses; it holds at most 8192 entities.
- Tests: `hitbox_tests` (including 30,000 rays checked against marching),
  `shots_at_what_a_player_sees_hit` (75 ms each way: at least 9 of 10 hit with
  compensation, none without) and the web scenario "a shot at where the target is
  drawn hits it" (no added latency).
- Limits: rays only (no swept projectiles or area damage); walls are not
  included; every entity with hitboxes is checked for each ray (no spatial
  index, not measured at large counts); at most 16 hitboxes an entity; the
  client sends the aim, so the room must validate the ray's origin and fire
  rate; the Rust SDK calls are not tested from a Rust room.

## Transport security (2026-11-27)

- Per-address limits (`[limits]`): game connections on all transports, signaling
  sockets, pending TLS handshakes and matchmaking requests. On by default (64
  connections, 20 requests a second), loopback exempt.
- Signaling requires a seat token or JWT when tickets or authentication are
  required.
- `[tls]` serves HTTPS, signaling over TLS and `wss://`; the native client speaks
  `wss://` and can trust extra certificates.
- Encrypted raw UDP: seats carry a `udpCredential`; `join_udp_secure`;
  `require_udp_encryption` ignores plain datagrams.
- Behaviour changes: the new default limits apply to existing deployments;
  signaling clients of servers that require tickets must send `?token=`;
  `WebRtcControl::Offer`, `NativeRoom::on_tick` and `SimLoopCtx` have new fields.
- Tests: `security_tests`, `secure_tests`, the encrypted cases in
  `udp_session_tests`, and per-address tests in `engine-signaling` and
  `engine-config`.
- Limits: the UDP protocol has had no independent review; QUIC clients cannot
  verify the server (self-signed certificate); certificates are read only at
  start; `require_seat_ticket`, `require_udp_encryption` and TLS are all off by
  default; no protection against packet floods; C calls for TLS and encrypted UDP
  are untested from C or C#; browsers were not tested against a TLS server;
  tested only on macOS over loopback.

## Shooter netcode limits (2026-11-27)

- Walls that stop rays, balls and blasts; swept balls for projectiles
  (`sweep`); `blast` queries. AssemblyScript and Rust rooms. Tests: the new cases
  in `hitbox_tests` (30,000 swept balls checked against marching), the Rust guest
  test and the web scenario "walls stop shots and blasts...".
- Raw UDP reliable messages ran in arrival order; they now run in the order sent.
  A fragmented message also left its own sequence number unused, which ordering
  would have waited on. Tests: `reliable_inputs_run_in_the_order_they_were_sent`,
  `reliable_packets_are_handed_on_in_order` and its neighbours.
- A lost last command never arrived; unanswered commands are now resent. Test:
  `a_lost_last_command_still_arrives`.
- The join reply carries the tick rate.
- Optional curved interpolation and drawing between prediction ticks.
- Behaviour changes: reliable UDP messages can now wait for a lost earlier one; a
  custom raw UDP client must number its reliable frames without gaps, or wait up
  to 32 messages or 8 s at each gap; walls block `raycast`.
- Limits: walls do not move; no spatial index for hit queries; projectiles are
  tested against targets at one moment per step; QUIC and unordered WebRTC do not
  order reliable messages; prediction still covers one entity's numbers; a quiet
  room's packet loss can still look like a standstill; no quantization, congestion
  control or replay; the new C calls are untested from C or C#.
