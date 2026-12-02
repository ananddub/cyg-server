# E2E Game-Flow Findings — cyg-server

**Branch:** `feat/netcode-and-sdk` · **Date:** 2026-11-29 · **Mode:** identify-only (no product code changed)

Every user journey was exercised end-to-end against a real `cyg-server` process and the real
Rust WASM guest: matchmake → connect → join → in-room (state/messages/commands) →
leave / drop / reconnect / queue / webhook / rate-limit, over **all four transports**.

## Priority lens: Rust-first (engine-sdk + cyg-web)

The AssemblyScript SDK (`sdk/server/assemblyscript`) is the first generation; the going-forward
stack is **Rust guests via `engine-sdk`, browser/Node clients via `cyg-web` (pkg), and shared
deterministic sim via `cyg-shared-engine`**. Read the findings through that lens:

- **Rust-path blockers first**: A1 (`NetCtx::broadcast` invisible to clients), A2 (dead
  `[lifecycle]` knobs), A4 (Rust auto-sync loses TIME stamps — the *AS* SDK's default sync
  stamps, the Rust derive path does not), plus the cyg-web parity gaps below.
- **cyg-web is the future client** — it is strictly narrower than legacy `cyg.js`: no
  `onTimedState`, no `clockRoundTrip`/`stateTime`, single-field `interpolate` only (no
  `extrapolate`/multi-field rules), no spawn prediction (`spawnPredict/confirmSpawn`), no sim
  reconciler (`simBind/simView`), no `defineInput` equivalent surfaced from JS (typed inputs
  must be encoded in Rust or by hand). Everything legacy `cyg.js` can do that `cyg-web` cannot
  is a Rust-path gap by definition.
- **Server-wide** (both paths, unchanged priority): A3 (no server-side leave webhook), A5
  (single-attempt fresh reconnect), A6 (1006 without reason), A7 (wrong-path burns ticket).
- **AS-legacy-only**: none of the findings are AS-only blockers; the AS suite remains valuable
  purely as server-behavior coverage. The `sdk/server/assemblyscript` SDK itself is now
  legacy-maintenance, not the target.

## What ran (reproducible)

| Suite | Command | Result |
|---|---|---|
| Rust workspace baseline | `cargo test --workspace` | **65 binaries, 0 failed** |
| engine-server (incl. new transport flows) | `cargo test -p engine-server` | **115 passed** (113 + 2 new) |
| Rust guest full-stack (cyg.js) | `node --test sdk/client/web/rust_e2e.test.mjs` | 1/1 ✔ |
| cyg_web parity (pkg) | `node --test sdk/client/web/cyg_web_e2e.test.mjs` | 1/1 ✔ |
| AssemblyScript 15 scenarios | `node --test --test-force-exit sdk/client/web/e2e.test.mjs` | 15/15 ✔ (needs `npm install` in sdk/server/assemblyscript — silently skipped without it) |
| connection + cyg unit | `node --test connection.test.mjs cyg.test.mjs` | 19 pass, 1 skip (live `CYG_URL` test, by design) |
| **New flow matrix** | `node --test sdk/client/web/flows_e2e.test.mjs` | **16/16 ✔** |
| **New transport lifecycles** | `cargo test -p engine-server flows_transport` | **2/2 ✔** (QUIC, WebRTC) |

Files added by this audit (test-infra only, product code untouched):

- `sdk/client/web/flows_e2e.test.mjs` — 16-test flow matrix (HTTP+WS+ cyg_web+ predictWasm+ 429)
- `crates/engine-server/src/flows_transport_tests.rs` — QUIC & WebRTC full lifecycle (registered in `lib.rs`)
- `crates/cyg-web/tests/fixtures/predict_basic/` — first-ever fixture for `room.predictWasm` / `export_predict_step!`

## Post-fix verification re-run

After the broadcast-envelope fix landed in `engine-sdk`, everything was re-verified:

| Check | Result |
|---|---|
| `cargo test --workspace --no-fail-fast` | 64/65 binaries ok — **1 failure: A9** (stale review test) |
| `node --test sdk/client/web/flows_e2e.test.mjs` | **16/16 ✔** (A1 test updated to pin the fixed behavior) |
| `flows_transport_tests` (QUIC + WebRTC lifecycles) | ok (inside engine-server's 115 passed) |
| A2 (`[lifecycle]` dead knobs) | **still open** — no consumer added |
| A3 (no server-side leave webhook) | **still open** |
| A4 (Rust auto-sync never TIME-stamped) | **still open** — `push_state` still unstamped |
| A5 (fresh reconnect single-attempt) | still open (test passes via app-level retry) |
| A6 (refused WS join = bare 1006) | still open |
| A7 (wrong-path attempt burns ticket) | still open |

---

## A. Findings confirmed by end-to-end tests

### A1. `NetCtx::broadcast()` raw bytes are invisible to every client SDK — **FIXED & VERIFIED** ✅
**Was:** guest broadcast reached the socket with no tag envelope (`host_broadcast`,
`engine-wasm/src/host.rs:246-255`, pushes bytes as-is) and every SDK silently dropped the
unknown-tag frame.
**Fix (now in tree):** `NetCtx::broadcast`/`broadcast_fast` wrap the payload with
`encode_message("broadcast", data)` and a `broadcast_raw` escape hatch was added for guests
that frame manually (`engine-sdk/src/ctx/net.rs:24-39`).
**Verified:** E2E test `raw broadcast now arrives as a tagged 'broadcast' message (A1 fixed)`
in `flows_e2e.test.mjs` — the wire carries `[0x02]["broadcast"][payload]` and the web SDK
delivers it as the named message `"broadcast"`.
**Follow-up:** the fix broke one existing regression test — see A9 below.

### A9. The A1 fix broke `rust_guest_builds_and_can_hold_a_seat` — **P2, must fix before commit**
**Flow:** `cargo test --workspace` (post-A1-fix re-run).
**Evidence:** `engine-wasm/src/review_tests.rs:271` asserts the fixture's `range` broadcast
output as an exact string. `NetCtx::broadcast` now prepends the TAG_MESSAGE envelope
(`[0x02][len 9]["broadcast"]`), so the actual output is
`"\u{2}\t\0broadcast10:7@4.0 …"` while the expected string still starts at `10:7@4.0`.
**This is the only failing test in the workspace right now** (64/65 binaries ok). The
expected string needs the envelope prefix (or the test should feed the broadcast through
`broadcast_raw`), and my updated flows probe covers the new wire format end-to-end.

### A2. `lifecycle.peer_idle_ms` and `lifecycle.seat_hold_secs` are dead config knobs — **P1 (re-verified: still open)**
**Flow:** operator tunes idle eviction / seat reservation TTL in `[lifecycle]`.
**Evidence (static, verified by grep):** both are declared, clamped and documented in
`crates/engine-config/src/lifecycle.rs:17-24` but **never read anywhere**. The pump's real
timeouts are hardcoded `PumpOptions::default()` values (idle 30 s, heartbeat 10 s,
`engine-server/src/net/options.rs:42-43`); `host.rs:173-180` populates `PumpOptions` only with
`require_seat_ticket / limits / udp_secret / encryption / tick_rate`. Setting
`peer_idle_ms = 600` in TOML changes nothing. (`room_max_seconds` and `reap_idle_secs` *are*
consumed — `engine-manager/src/rooms.rs:494-497`, `sim.rs:745`.)

### A3. The server never notifies the backend on leave — webhooks are guest-initiated only — **P2**
**Flow:** player leaves → operator's "database hook".
**Evidence:** E2E `consented leave` (flows_e2e) — no webhook fires for the Rust guest. All
server-side webhooks come solely from `wr.take_webhooks()` (`engine-server/src/sim.rs:268-296`);
the `"left"` hook seen in the AS suite is requested by the guest itself
(`sdk/server/assemblyscript/test/game_room.ts:162`). `on_dispose` delivery also only flushes
guest-requested webhooks (`sim.rs:317-322`). A room author who forgets to call
`ctx.webhook(...)` leaves the backend permanently uninformed about seat churn.

### A4. Rust-guest auto-synced state is never TIME-stamped; `onTimedState` can never fire — **P2, Rust-path regression vs AS**
**Flow:** client clock interpolation on Rust SDK rooms.
**Evidence:** E2E `PROBE onTimedState` — with active state traffic, `onStateChange` fires,
`onTimedState` fires zero times over repeated runs. The mechanism is now pinned precisely:
- The **AS SDK always stamps**: its sync wrapper goes through `host_sync_timed` with
  `serverMs` + `inputSeq` (`sdk/server/assemblyscript/cyg.ts:644`), and the host stamps those
  frames (`engine-wasm/src/host.rs:307-361`). That is why AS scenario 4 ("the client follows
  the server's clock") passes.
- The **Rust derive path never stamps**: `StateTracker::flush` / `MapTracker::flush` →
  `NetCtx::sync_state` → `host_sync_state` → `push_state` (`host.rs:124-133`) which does not
  call `stamp_state` (unlike `host_entity_remove` at `:355-374` and snapshots).
- A manual escape hatch exists — `NetCtx::sync_timed(pid, s_now_ms, input_seq, ...)`
  (`engine-sdk/src/ctx/net.rs:93`) — but it pushes server-clock bookkeeping onto every room
  author, and the `#[derive(AutoSync)]`/`sync_all` default (the advertised ergonomics) cannot
  reach it. Since `cyg-web` additionally exposes **no** `onTimedState` at all, the Rust-first
  stack currently has no interpolation-grade timing on any default path.

### A5. Fresh `Client.reconnect(reconnectionToken)` is a single attempt — **P2**
**Flow:** app crashes / socket dies → new client resumes the held seat.
**Evidence:** E2E `fresh Client.reconnect(token)` — the first attempt raced the server
processing the loss (seat not yet held) and failed with 1006; only app-level retries
recovered. Auto-reconnect on a *live* Room object retries internally, but the fresh-client
path (`cyg.js:1790`) resolves the join once and gives up — the exact scenario of a page
reload right after a network cut.

### A6. Refused WebSocket joins close as abnormal 1006 with no reason — **P2**
**Flow:** invalid seat token / wrong room path / refused join over WS.
**Evidence:** E2E `join refusal matrix` — all refusals close with code **1006** within ~3 ms
(the connection is dropped without a WS close frame). Raw-UDP peers get an explicit
`CLOSE_REFUSED` 1008. A WS client cannot distinguish "bad ticket" from "network died", which
drives the wrong reconnect behavior in `cyg.js` (anything ≠ 4000/4001 looks like a loss).

### A7. A wrong-room-path attempt burns a Reserved seat ticket — **P2**
**Flow:** client presents a valid ticket on the wrong `wsPath` (typo, stale URL).
**Evidence:** E2E `join refusal matrix` + `engine-server/src/net/ws.rs:88-96` — for
`SeatClaim::Reserved` the reservation is **released** (`release_reservation`), so a subsequent
correct-path join with the same token fails. (Held-session resumes are re-held — good.)
One bad URL costs the player their seat.

### A8. `predictWasm` had zero coverage of any kind — **P2 → now covered**
**Evidence:** grep found the API only in its three implementation files
(`crates/cyg-web/src/room.rs:132`, `cyg-shared-engine/src/wasm_step.rs`, pkg d.ts). New E2E
`predictWasm over cyg_web` (flows_e2e) + fixture `crates/cyg-web/tests/fixtures/predict_basic/`
now prove the whole chain works: wasm loads → `cyg_vals_buf`/`cyg_cmd_buf`/`cyg_predict_step`
C ABI runs → prediction leads the server → converges after the authoritative delta.

---

## B. Disconnected seams found by static trace (not directly E2E-reachable)

| # | Finding | Evidence | Sev |
|---|---|---|---|
| B1 | **`engine-schema`'s entire bitcode wire protocol is dead code on the server.** `engine-server` has no dependency on it; `WireMessage`, `DynamicDeltaBatch`, `BaselineDeltaBatch`, `split_by_reliability`, `partition_owner_fields`, LZ4 snapshots are used only by its own tests/benches and a non-default re-export (`engine-webrtc-protocol` `schema` feature). The live state sync is the tag/op/kind protocol in `engine-webrtc-protocol/src/state.rs`. Any SDK written against `engine-schema::WireMessage` will not interoperate with this server. | `engine-server/Cargo.toml` deps; `engine-schema/src/packet.rs` | P2 |
| B2 | **`SimCommand::Event` is a no-op stub** — declared (`engine-bus/src/init/msg.rs:158-162`), matched and ignored (`sim.rs:585`), sent by nobody. | sim.rs:585 | P3 |
| B3 | **Inbound `Opcode::State/Event/Checksum` frames are silently dropped** (`net/pump.rs:123` `_ => return`). A regression test pins the Input-only invariant (`src/tests.rs:6`), so this is intentional — but `State`/`Checksum` opcodes exist in the protocol for no inbound purpose. | pump.rs:123 | P3 |
| B4 | **`MatchFinished` is never constructed**; `wr.take_winner()` is only debug-logged (`sim.rs:708-710`). Match results reach the operator only if the guest asks for a webhook. | sim.rs:708 | P3 |
| B5 | **Queue starvation is silent** — `start_match` failing (e.g. `max_rooms` reached) leaves the group queued with no notification (`rooms.rs:187-193`). | rooms.rs | P3 |
| B6 | **The WS game port is derived, not configured** (`ws_port = cfg.port + 1`, `host.rs:156-161`) and `SeatReservation.wsPort` advertises it verbatim — breaks behind NAT/proxy rewrites. | host.rs:156 | P3 |
| B7 | **QUIC identity is self-signed "localhost"** (`net/pump.rs:214`): unlike raw UDP (`UdpSecret`) and WS (TLS), QUIC clients cannot authenticate the server without pinning. Our new QUIC test itself had to trust any certificate. | pump.rs:214 | P3 |
| B8 | **`QuicEngine::send_reliable_stream` opens a fresh uni stream per reliable frame** (`engine-net/src/quic.rs:248-263`) — correct (each frame self-delimited) but wasteful for chatty reliable traffic. | quic.rs:248 | P3 |
| B9 | **SDK plugin hooks have holes** — `PluginSet` has no `on_auth`/`on_drop`/`on_reconnect`/`on_command`/`on_input`; the generated `on_input` routes only envelope Messages to plugins (raw inputs bypass), and `on_command`/`on_drop`/`on_reconnect` bypass plugins entirely (`engine-sdk-macros/src/game_room.rs:238-304`). Plugins cannot gate joins. | game_room.rs | P3 |
| B10 | **`QueueRoom::matched_batches` is written and never read** (`engine-sdk/src/plugins/queue.rs`); **SDK `LobbyRoom` is an island** — listings only via manual `upsert_room`, nothing pipes live rooms into it (the server's builtin lobby uses its own `publish_lobby_events`). | plugins/queue.rs, lobby.rs | P3 |
| B11 | **`dispatch_msg!` is gone but still referenced** — the macro lived in the deleted `engine-sdk/src/macros.rs` (commit `f796781`); the test named `room_clock_and_dispatch_msg_macro` (`engine-sdk/src/tests.rs:562`) no longer tests any dispatch macro. | tests.rs:562 | P3 |
| B12 | **WS poller failures are swallowed** — `register_readable` errors ignored (`net/pump.rs:208 let _ =`), and `MioPoller::new` failure silently disables the whole pump (`pump.rs:201-203`). | pump.rs:201 | P3 |

---

## C. Flows verified working end-to-end (no action needed)

- **Matchmake HTTP surface**: all four methods, `/matchmake/rooms`, `/matchmake/consume/{token}`
  (exactly-once), `/readyz`, `/metrics`, CORS preflight (AS suite), reservation JSON fields.
- **Rate limiting**: `[limits] exempt_loopback=false` + burst → HTTP 429 after 3 immediate
  requests (flows_e2e, own server; Rust-side equivalent in `security_tests.rs`).
- **Join lifecycle**: JOINED(0x07) → schema(0x04) → snapshot(0x01) → SYNC_END(0x05) ordering;
  JWT `sub` → room identity; expired JWT 401; `on_auth` refusal frees the seat for reuse.
- **In-room**: reliable diffs (`hit`), unreliable diffs (`move`), named messages, typed
  `CygInput` → `CygMessage` events (`onEvent`/`onAnyEvent`), numbered commands + `COMMAND_ACK`,
  `lastCommandAck`, `ping`/`serverTime`/`tickRate`/`clockRoundTrip`.
- **Multi-client**: late-joiner snapshot, presence onAdd/onRemove, room isolation,
  `joinOrCreate` never crowds a full room, `joinById` refuses it.
- **Leave / drop / reconnect**: consented leave = close 4000 + instant seat free;
  drop → held seat → resume with **held messages flushed in order** and state restored
  (also fake-socket-tested 13 ways in `connection.test.mjs`).
- **Queue → match → lobby**: `match_ready` with seat, `consumeSeatReservation`, configured
  `match_room`, lobby `+` announcement (AS scenario 15 + flows_e2e).
- **Empty-room reaping** (`reap_idle_secs`) — room vanishes from matchmaking, `joinById` 404.
- **Transports**: WS (rust_e2e, ws_session_tests), plain UDP (`udp_session_tests`),
  **encrypted UDP** (`an_encrypted_session_plays_resumes_and_leaves` — join/fragment/resume/leave),
  **QUIC** and **WebRTC data channels** (new `flows_transport_tests.rs`: token join → JOINED →
  echo traffic → leave → seat freed), WSS/TLS (`security_tests.rs`).
- **Prediction**: JS step fns (cyg.js unit+AS scenario 7) and now the WASM step ABI (A8).

## D. Test-infrastructure findings

1. **The two flagship e2e suites silently skip** when `target/debug/cyg-server` is missing
   (`{ skip: missing }`), and the 15-scenario AS suite silently skipped in our first baseline
   run until `npm install` in `sdk/server/assemblyscript` was run. Combined with **no CI at
   all** (no `.github/`), nothing guarantees these suites ever ran on any machine.
2. **The spawn harness is duplicated 3×** (`testing/stack.mjs`, `rust_e2e.test.mjs`,
   `cyg_web_e2e.test.mjs` — freePorts/until/config/spawn/readyz) plus the new flows file;
   a shared helper would remove drift risk (as evidenced by this audit needing to re-derive it).
3. **One live-server test path only runs with `CYG_URL` set** (`cyg.test.mjs` joinOrCreate) —
   skipped in every automated run.
4. `crates/cyg-bench/README.md` lists 11 suites but `Cargo.toml` declares 12 (the new
   `benches/sdk.rs` predates the README).
5. Documentation drift: README's verification matrix is accurate only if someone manually
   builds the server, both guest wasm artifacts, and the AS SDK first — none of it is scripted
   in one place (the flows suite rebuilds the guest itself; the AS suite does not).

## Severity legend

- **P1** — a documented, reachable flow is broken for users today.
- **P2** — real gap with workaround or limited blast radius; fix before release.
- **P3** — smell / dead code / sharp edge; schedule at leisure.

*No product code was changed in this audit. Reproduce any A-item with
`node --test sdk/client/web/flows_e2e.test.mjs` or
`cargo test -p engine-server flows_transport`.*
