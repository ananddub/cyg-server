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
- Reliable packets are delivered exactly once but not necessarily in send order.
- A raw UDP client must acknowledge reliable frames, or it is disconnected after about 6 seconds.
- There are no per-address limits and signaling has no authentication: one host can still use up the connection limit.
- All rooms share one simulation thread, and one guest call may run up to the watchdog budget.
- Many configuration settings are still unused (transports, peer idle, seat TTL, quotas, drain grace, persistent rooms, patch rate, room variants).
- Breaking changes: seat token format, `cyg-client` wire behaviour, voice sender id, signaling rejects foreign `from`, Rust `StateSync` trait, `join_peer` no longer consumes reservations.
