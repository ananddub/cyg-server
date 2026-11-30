# Game Flow E2E Test Plan — Identify Problems (No Fixes)

## Context
cyg-server workspace (branch `feat/netcode-and-sdk`, mid-refactor) mein har game flow ko end-to-end verify karna hai — matchmake → connect → join → in-room → leave/reconnect/queue/webhook — **all transports** (WS/HTTP, UDP/secure-UDP, QUIC, WebRTC). Product code **fix nahi** karna; problems identify karke report file + chat summary dena hai. Exploration already found suspect disconnections (engine-schema bitcode server pe dead code, `SimCommand::Event` no-op, rust-guest state TIME-stamp missing, `matched_batches` unused, predictWasm untested, etc.) — tests inko confirm/refute karenge.

## Tools/Crates (sab existing, koi naya dependency nahi)
- JS e2e: `node:test` runner + `cyg.js` client + `cyg_web` pkg client + `rust_guest` wasm fixture
- Harness pattern reuse: `sdk/client/web/rust_e2e.test.mjs` (freePorts/spawn/readyz/until) + `sdk/client/web/testing/stack.mjs` (webhook backend on port 0)
- Rust e2e: `engine-server` `review_tests::Server` harness (WAT guest + real pump), `cyg-client` (`join_ws`, `join_udp`, `join_udp_secure`), `rtt_tests.rs` ke str0m/quinn_proto client patterns, `security_tests.rs` ka full `serve_until_shutdown` pattern

## Phase 0 — Baseline (existing suites run karke record)
1. `cargo build -p cyg-server` + rust_guest wasm build
2. `cargo test --workspace` → failures = first findings
3. Node suites: `rust_e2e.test.mjs`, `cyg_web_e2e.test.mjs`, `e2e.test.mjs` (15 AS scenarios), `connection.test.mjs`, `cyg.test.mjs`
4. Note: dono naye suites silently skip hote hain agar `target/debug/cyg-server` missing — build karna zaroori

## Phase 1 — WS/HTTP flow matrix (naya suite)
New: `sdk/client/web/flows_e2e.test.mjs` (harness from rust_e2e pattern; config with `[rooms.queue] max_clients=2 match_room="game"`, `[webhook] url/secret`, `[lifecycle]` short knobs; local webhook backend). ~12 test groups, har user-flow ek test:
1. **Matchmake HTTP**: joinOrCreate/create/join/joinById, `/matchmake/rooms`, lobby events long-poll, `/matchmake/consume/{token}`, 429 rate-limit, CORS preflight, readyz, metrics
2. **Join refusal matrix**: auth-refused (`name:"forbidden"`), galat seatToken, wrong wsPath room, refusal ke baad seat freed (rejoin possible)
3. **Join lifecycle**: JOINED frame, schema, snapshot, entity onAdd, join options, JWT claims via `client.auth`
4. **In-room**: reliable diff (`hit`), unreliable (`move`), named msg, typed `CygInput`→`CygMessage`, commands + COMMAND_ACK, ping/serverTime/tickRate
5. **Multi-client**: broadcast isolation (sender ko apna nahi), presence onAdd/onRemove, late-joiner snapshot, private fields dusre client ko na dikhen
6. **Leave**: consented close 4000, seat turant freed, webhook `left`, onLeave
7. **Drop/reconnect**: onDrop → held seat → reconnect → snapshot restored → held messages **in order** flush; fresh `Client.reconnect(reconnectionToken)`; seat-hold expiry
8. **Queue→match→lobby**: queue join → `match_ready` → `consumeSeatReservation` → match room join → lobby `+` events
9. **Webhooks**: HMAC signature verify, room reap → `on_dispose` webhook, timeout
10. **Eviction**: idle peer eviction (`peer_idle_ms`), close codes
11. **Room settings**: lock/unlock, full room → joinOrCreate naya instance banaye
12. **Suspect probes**: `onTimedState` rust guest pe kabhi fire hota hai ya nahi (TIME-stamp bug), refused WS join ka close code 1006, etc.

## Phase 2 — Rust transport e2e (engine-server)
Pehle existing coverage verify: `udp_session_tests` (incl. `join_udp_secure`), `ws_session_tests`, `rtt_tests`, `security_tests` — record kya covered hai.
New: `crates/engine-server/src/flows_transport_tests.rs` + `mod` line in `lib.rs`:
- **QUIC full session**: quinn_proto Endpoint client (rtt_tests pattern) → connect → `Opcode::Join` seat token → JOINED receive → input send → state receive → leave
- **WebRTC full session**: str0m `Rtc` + signaling WS (security_tests pattern, full `serve_until_shutdown`) → signaling auth check → offer/ICE → datachannel join → state → leave
- **Secure-UDP lifecycle gaps**: existing tests sirf connect cover karte hain to missing legs (receive state, input, reconnect) add karunga

## Phase 3 — (stretch) predictWasm
`predictWasm` (cyg-web + `cyg-shared-engine::export_predict_step!`) ka zero coverage hai — chhota fixture wasm build karke node test. Agar fixture build heavy nikla to statically document karke report mein daalunga.

## Phase 4 — Findings report
New: `e2e-findings.md` (workspace root) — categories:
- **A. Broken flows** (test fail hua, evidence + repro test name)
- **B. Disconnected seams** (dead code / stubs: engine-schema bitcode, `SimCommand::Event`, plugin hook holes, QueueRoom/LobbyRoom islands)
- **C. Untested-suspect flows** (jo ab bhi bina test ke raha)
- **D. Test-infra issues** (silent skips, 3× duplicated harness, no CI)
Har finding: flow, repro (test + command), evidence `file:line`, severity P0–P3. **Koi code fix nahi.**
Chat mein Hinglish summary + pass/fail matrix.

## Verification
- Sab suites ka final run: `cargo test --workspace` + 5 node suites + naye suites — pass/fail matrix report mein
- Har finding ke liye reproducible command ho (test name ya static evidence)
- Confirm: product crates (`crates/*` non-test code, `sdk/client/web/cyg.js`) mein zero functional changes — sirf naye test files + `lib.rs` ek mod line + (agar zaroori) rust_guest fixture extension (test-infra only)