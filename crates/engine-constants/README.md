# `engine-constants`

Centralized, zero-dependency **Single Source of Truth** for all compile-time constants, protocol contracts, safety bounds, and tuning parameters across the entire `cyg-server` workspace.

> **Design Rule:** Every engine crate imports and re-exports its constants from here. This eliminates scattered magic numbers while preserving zero external dependencies and sub-second compile times (including `wasm32-unknown-unknown` targets).

---

## Quick Navigation: "Kya Tune / Check Karna Hai?"

| Scenario / Goal | Module to Open | Key Constants |
|---|---|---|
| **Latency, packet loss, ya congestion (AIMD) tune karna hai** | [`net.rs`](#5-netrs--engine-net--netcode), [`webrtc.rs`](#12-webrtcrs--engine-webrtc-protocol) | `INITIAL_CWND_PACKETS`, `RTT_SPIKE_THRESHOLD_MS`, `AIMD_BACKOFF_FACTOR`, `SEND_WINDOW`, `GAP_TIMEOUT_MS` |
| **MTU / packet size ya bandwidth budget control karna hai** | [`net.rs`](#5-netrs--engine-net--netcode), [`schema.rs`](#7-schemars--engine-schema) | `DEFAULT_MAX_PACKET_BYTES` (`1200`), `OWNER_ENTITY_PRIORITY`, `INTERACTING_ENTITY_PRIORITY` |
| **Hitbox damage, bone IDs, ya lag compensation rewind tune karna hai** | [`physics.rs`](#6-physicsrs--engine-physics), [`core.rs`](#3-corers--engine-core) | `HEADSHOT_DAMAGE_MULTIPLIER` (`2.5`), `DEFAULT_HISTORY_SECONDS` (`1.5`), `BONE_HEAD`, `STALE_TICKS` |
| **Server RAM, channel backpressure, ya frame limits control karna hai** | [`bus.rs`](#1-busrs--engine-bus), [`wasm.rs`](#11-wasmrs--engine-wasm) | `DELTA_SOFT_LIMIT`, `DELTA_HARD_LIMIT`, `MAX_OUTBOUND_BYTES`, `MAX_GUEST_READ`, `FRAME_BYTES` |
| **Matchmaking, seat TTL, rate limits, ya close codes dekhne hain** | [`server.rs`](#9-serverrs--engine-server), [`manager.rs`](#4-managerrs--engine-manager) | `DEFAULT_SEAT_TTL_MS`, `DEFAULT_CREATE_RPS`, `CLOSE_KICKED` (`4001`), `MAX_ROOM_NAME_LEN` |
| **WebRTC signaling / TLS handshake limits dekhni hain** | [`signaling.rs`](#10-signalingrs--engine-signaling) | `MAX_HANDSHAKES`, `HANDSHAKE_TIMEOUT`, `MAX_SIGNAL_BYTES`, `MAX_SIGNAL_PEERS` |
| **WASM Guest ABI tags / opcodes dekhne hain** | [`sdk.rs`](#8-sdkrs--engine-sdk) | `OP_UPSERT`, `OP_REMOVE`, `KIND_*`, `TAG_*`, `MAX_BLAST_HITS` |

---

## Complete File-by-File Reference

### 1. [`bus.rs`](src/bus.rs) — `engine-bus`
Internal lock-free channel capacities, input limits, and delta backpressure watermarks.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_INPUT_BYTES` | `usize` | `16 * 1024` (16 KB) | Safety Guard | Maximum raw client input frame size accepted into simulation. |
| `COMMAND_CAP` | `usize` | `4096` | Safety Guard | Bound for command channel buffer capacity. |
| `WEBHOOK_CAP` | `usize` | `4096` | Safety Guard | Bound for webhook reply/request channel capacity. |
| `DELTA_SOFT_LIMIT` | `usize` | `65_536` | Safety Guard | Queued outbound frames beyond which unreliable deltas are shed. |
| `DELTA_HARD_LIMIT` | `usize` | `262_144` | Safety Guard | Queued outbound frames beyond which all frames are shed to protect memory. |
| `STATUS_CAP` | `usize` | `8` | Safety Guard | Capacity for room status broadcast channel. |
| `RELOAD_CAP` | `usize` | `4` | Safety Guard | Capacity for hot-reload event channel. |
| `MAP_RELOAD_CAP` | `usize` | `8` | Safety Guard | Capacity for map reload event channel. |
| `SETTINGS_CAP` | `usize` | `8` | Safety Guard | Capacity for shared settings update channel. |
| `EVENT_CAP` | `usize` | `256` | Safety Guard | Capacity for generic room event channel. |
| `MATCH_CAP` | `usize` | `64` | Safety Guard | Capacity for matchmaking ticket channel. |
| `SNAPSHOT_CAP` | `usize` | `8` | Safety Guard | Capacity for snapshot broadcast channel. |
| `FETCH_CAP` | `usize` | `8` | Safety Guard | Capacity for data fetch request channel. |
| `OWNERSHIP_CAP` | `usize` | `32` | Safety Guard | Capacity for ownership transfer channel. |
| `SEAT_CAP` | `usize` | `256` | Safety Guard | Capacity for seat reservation channel. |
| `STAT_CAP` | `usize` | `512` | Safety Guard | Capacity for telemetry statistics channel. |
| `VOICE_CMD_CAP` | `usize` | `512` | Safety Guard | Capacity for voice command channel. |

---

### 2. [`config.rs`](src/config.rs) — `engine-config`
Key rotation identifiers, lifecycle bounds, and development defaults.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `CURRENT_KEY_ID` | `&str` | `"current"` | Protocol/Config | Label for the currently active signing key. |
| `PREVIOUS_KEY_ID` | `&str` | `"previous"` | Protocol/Config | Label for the previous signing key during rotation. |
| `MAX_WINDOW_SECONDS` | `u64` | `7 * 24 * 60 * 60` (7 days) | Safety Guard | Maximum allowable maintenance/lifecycle window in seconds. |
| `DEV_SEAT_SECRET` | `&str` | `"cyg-dev-seat-secret"` | Dev Default | Default development fallback seat authorization secret. |

---

### 3. [`core.rs`](src/core.rs) — `engine-core`
Core simulation entity bounds and rewind expiration thresholds.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_REWIND_ENTITIES` | `usize` | `8_192` | Safety Guard | Maximum rewind entities tracked in core history buffer per room. |
| `MAX_HITBOXES` | `usize` | `16` | Safety Guard | Maximum hitboxes supported per entity in core rewind. |
| `MAX_WALLS` | `usize` | `4_096` | Safety Guard | Maximum static collision walls supported in core physics. |
| `STALE_TICKS` | `f32` | `2.5` | Tuning Knob | Ticks beyond which unrecorded historical state samples are treated as stale. |

---

### 4. [`manager.rs`](src/manager.rs) — `engine-manager`
Room registry naming limits.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_ROOM_NAME_LEN` | `usize` | `64` | Safety Guard | Longest room identifier / room name accepted from the network. |

---

### 5. [`net.rs`](src/net.rs) — `engine-net` & Netcode
MTU budgeting, RFC 9002 / Gaffer AIMD congestion control, bitstream quantization, and `mio` transport limits.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `DEFAULT_MAX_PACKET_BYTES` | `usize` | `1200` | Tuning Knob | Safe public internet UDP payload MTU limit without IP fragmentation. |
| `IP_UDP_HEADER_OVERHEAD_BYTES` | `usize` | `28` | Protocol/Wire | Conservative IPv4 (20B) + UDP (8B) header overhead. |
| `BATCH_PREAMBLE_BYTES` | `usize` | `16` | Protocol/Wire | Estimated preamble overhead for sequence numbers, ticks, and counts. |
| `SAFETY_MARGIN_BYTES` | `usize` | `16` | Tuning Knob | Safety margin to guarantee serialized packets stay below MTU. |
| `DEFAULT_MAX_ENTITIES_PER_PACKET` | `usize` | `64` | Tuning Knob | Default cap on entity updates packed into a single packet. |
| `INITIAL_CWND_PACKETS` | `usize` | `4` | Tuning Knob | Initial congestion window in packets during Slow Start. |
| `MIN_CWND_PACKETS` | `usize` | `2` | Tuning Knob | RFC 9002 minimum congestion window in packets. |
| `MAX_CWND_PACKETS` | `usize` | `256` | Safety Guard | Maximum congestion window in packets to avoid queue bloat. |
| `INITIAL_SSTHRESH_PACKETS` | `usize` | `64` | Tuning Knob | Initial slow-start threshold before switching to Congestion Avoidance. |
| `AIMD_BACKOFF_FACTOR` | `f32` | `0.5` | Tuning Knob | Multiplicative decrease factor on loss/congestion (50% reduction). |
| `AIMD_ADDITIVE_INCREASE_PACKETS` | `usize` | `1` | Tuning Knob | Additive increase packets per RTT in Congestion Avoidance. |
| `INITIAL_RTO_MS` | `f32` | `50.0` | Tuning Knob | Initial guessed retransmission timeout (ms) before first RTT sample. |
| `MIN_RTO_MS` | `f32` | `10.0` | Tuning Knob | Minimum RTO clamp (ms). |
| `MAX_RTO_MS` | `f32` | `1000.0` | Tuning Knob | Maximum RTO clamp (ms). |
| `RTT_SPIKE_THRESHOLD_MS` | `f32` | `250.0` | Tuning Knob | Gaffer RTT spike threshold (ms) triggering early bufferbloat backoff. |
| `RTT_SPIKE_FACTOR` | `f32` | `1.5` | Tuning Knob | Relative RTT multiplier (`rtt > srtt * 1.5 + 50.0`) to avoid false triggers on slow links. |
| `RTT_SPIKE_OFFSET_MS` | `f32` | `50.0` | Tuning Knob | Baseline RTT spike offset (ms). |
| `DEFAULT_FLOAT_QUANTIZED_BITS` | `u32` | `14` | Tuning Knob | Default bit width for quantized floats (`42` bits per `Vec3`). |
| `DEFAULT_WORLD_POS_MIN` | `f32` | `-1000.0` | Tuning Knob | Default min coordinate bound (meters) for quantized positions. |
| `DEFAULT_WORLD_POS_MAX` | `f32` | `1000.0` | Tuning Knob | Default max coordinate bound (meters) for quantized positions. |
| `UDP_TOKEN_ID` | `usize` | `0` | Internal | `mio::Token` ID for UDP socket. |
| `WS_LISTENER_TOKEN_ID` | `usize` | `1` | Internal | `mio::Token` ID for WebSocket TCP listener. |
| `WS_PEER_TOKEN_BASE` | `usize` | `16` | Internal | Base `mio::Token` offset for connected WebSocket peers. |
| `WS_MAX_MESSAGE_BYTES` | `usize` | `64 * 1024` (64 KB) | Safety Guard | Largest inbound WebSocket message/frame accepted. |
| `WS_MAX_WRITE_BUFFER_BYTES` | `usize` | `1024 * 1024` (1 MB) | Safety Guard | Outbound WS write buffer cap before disconnecting slow readers. |
| `QUIC_MAX_STREAM_MESSAGE` | `usize` | `64 * 1024` (64 KB) | Safety Guard | Maximum QUIC stream message size. |
| `NET_STATS_INTERVAL` | `Duration` | `1s` | Tuning Knob | Interval for reporting transport peer statistics and RTT. |

---

### 6. [`physics.rs`](src/physics.rs) — `engine-physics`
Simulation timesteps, gravity, Valve Source skeletal bone IDs, damage multipliers, and rewind history bounds.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `DEFAULT_FIXED_TIMESTEP_SECS` | `f32` | `1.0 / 60.0` | Tuning Knob | Standard 60 Hz fixed simulation timestep (~16.67 ms). |
| `COMPETITIVE_TIMESTEP_SECS` | `f32` | `1.0 / 128.0` | Tuning Knob | Competitive 128 Hz fixed simulation timestep (~7.81 ms). |
| `DEFAULT_GRAVITY_Y` | `f32` | `-9.81` | Tuning Knob | Standard Earth gravity acceleration (m/s^2). |
| `DEFAULT_HISTORY_SECONDS` | `f64` | `1.5` | Tuning Knob | Max duration of skeletal pose history retained per entity. |
| `DEFAULT_SKELETON_HISTORY_CAPACITY` | `usize` | `128` | Tuning Knob | Ring buffer capacity for per-entity skeletal poses (~2.1s @ 60Hz). |
| `BONE_ROOT` .. `BONE_RIGHT_CALF` | `u8` | `0..=13` | Protocol Contract | Standard Valve humanoid bone indices (`BONE_HEAD = 5`, `BONE_CHEST = 3`, etc.). |
| `HEADSHOT_DAMAGE_MULTIPLIER` | `f32` | `2.5` | Tuning Knob | Critical damage multiplier for `BONE_HEAD` hits. |
| `CHEST_DAMAGE_MULTIPLIER` | `f32` | `1.0` | Tuning Knob | Base damage multiplier for chest/torso hits. |
| `LIMB_DAMAGE_MULTIPLIER` | `f32` | `0.75` | Tuning Knob | Reduced damage multiplier for arm and leg limb hits. |

*(Also re-exports `MAX_HITBOXES`, `MAX_REWIND_ENTITIES`, `MAX_WALLS` from `core.rs`.)*

---

### 7. [`schema.rs`](src/schema.rs) — `engine-schema`
Snapshot history, dirty field tracking, and Gaffer Priority Accumulator weights.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `DEFAULT_SNAPSHOT_HISTORY_CAPACITY` | `usize` | `64` | Tuning Knob | Snapshot ring buffer depth in ticks (~1.06s @ 60Hz). |
| `MAX_DIRTY_FIELDS` | `usize` | `64` | Architecture | Max dirty fields tracked in a single `u64` `DirtyMask` word. |
| `OWNER_ENTITY_PRIORITY` | `f32` | `1_000_000.0` | Tuning Knob | Priority weight ensuring client's own avatar is always sent first. |
| `INTERACTING_ENTITY_PRIORITY` | `f32` | `100.0` | Tuning Knob | Priority weight for actively interacting entities. |
| `IDLE_ENTITY_PRIORITY` | `f32` | `1.0` | Tuning Knob | Baseline priority weight for idle / at-rest entities. |

---

### 8. [`sdk.rs`](src/sdk.rs) — `engine-sdk`
Guest-side WASM ABI opcodes, wire field kinds, envelope tags, and FFI bounds.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_BLAST_HITS` | `usize` | `128` | Safety Guard | Maximum blast/ray hit results returned across FFI ABI boundary. |
| `OP_UPSERT`, `OP_REMOVE` | `u8` | `1`, `2` | Protocol Contract | State synchronization operation codes. |
| `KIND_I32`, `KIND_F32`, `KIND_BOOL`, `KIND_STR` | `u8` | `1..=4` | Protocol Contract | Wire field primitive type tags. |
| `TAG_STATE`, `TAG_MESSAGE`, `TAG_STATE_TIMED` | `u8` | `1..=3` | Protocol Contract | Envelope framing tags for guest-to-client messages. |

---

### 9. [`server.rs`](src/server.rs) — `engine-server`
Room tick rates, JWT auth, matchmaking rate limits, command queue, webhooks, WebSocket close codes, and transport lifecycle timers.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `DEFAULT_TICK_RATE` | `u32` | `60` | Tuning Knob | Default authoritative room tick rate (Hz). |
| `DEFAULT_SEAT_TTL_MS` / `DEFAULT_SEAT_TTL` | `u64` / `Duration` | `15_000` (15s) | Tuning Knob | Default matchmaker seat reservation time-to-live. |
| `LOBBY_HISTORY_SIZE` | `usize` | `1024` | Safety Guard | Number of lobby events retained for `?since=` replay. |
| `DEFAULT_CREATE_RPS` | `u32` | `100` | Safety Guard | Default room creation rate limit (requests/sec). |
| `DEFAULT_CREATE_BURST` | `u32` | `200` | Safety Guard | Default burst allowance for room creation requests. |
| `MAX_JOIN_OPTIONS_BYTES` | `usize` | `4 * 1024` (4 KB) | Safety Guard | Max JSON body size for join options. |
| `MAX_TRACKED_ADDRESSES` | `usize` | `16 * 1024` | Safety Guard | Max unique client IPs retained in rate-limit cache. |
| `MAX_TOKEN_LEN` | `usize` | `8 * 1024` (8 KB) | Safety Guard | Maximum JWT token length accepted. |
| `AUTH_CLOCK_LEEWAY_SECS` | `u64` | `5` | Tuning Knob | Clock skew leeway (seconds) for JWT `exp`/`nbf` validation. |
| `DEFAULT_WATCHDOG_PERIOD_MS` / `DEFAULT_WATCHDOG_PERIOD` | `u64` / `Duration` | `5` (5ms) | Tuning Knob | Interval at which `cyg-watchdog` ticks the WASM epoch counter. |
| `MAX_COMMAND_BACKLOG` | `usize` | `32` | Safety Guard | Max queued player commands before older ones are dropped. |
| `TARGET_COMMAND_BACKLOG` | `usize` | `2` | Tuning Knob | Target command buffer depth before catch-up credit triggers. |
| `MAX_COMMAND_CREDIT` | `u32` | `8` | Tuning Knob | Max ticks a player may bank ahead. |
| `MAX_COMMANDS_PER_TICK` | `usize` | `4` | Safety Guard | Hard cap on commands executed per player per tick. |
| `MAX_COMMAND_GAP_HOLD_TICKS` | `u32` | `3` | Tuning Knob | Ticks a missing command number is waited for (arrival jitter) before later ones run without it. |
| `MAX_RESPONSE_BYTES` | `usize` | `256 * 1024` (256 KB) | Safety Guard | Max HTTP webhook response body handed back to a room. |
| `WEBHOOK_POLL_INTERVAL` | `Duration` | `5ms` | Tuning Knob | Poll interval for async webhook dispatcher. |
| `WEBHOOK_SHUTDOWN_GRACE` | `Duration` | `10s` | Tuning Knob | Grace period to flush queued webhooks on server shutdown. |
| `DEFAULT_GROUP_SIZE` | `usize` | `2` | Tuning Knob | Default party/group size in matchmaker rooms. |
| `DEFAULT_MAX_WAIT_TICKS` | `u64` | `1280` | Tuning Knob | Max wait ticks (~21s @ 60Hz) before matchmaker fills/starts. |
| `DEFAULT_MATCH_ROOM` | `&str` | `"match"` | Config Default | Default room variant name for matchmaking. |
| `MATCH_SEAT_TTL_MS` | `u64` | `15_000` | Tuning Knob | Seat hold duration (ms) for matched players. |
| `MAX_CONSECUTIVE_TRAPS` | `u32` | `3` | Safety Guard | Consecutive WASM traps before a broken room is destroyed. |
| `CLOSE_CONSENTED` | `u16` | `4000` | Protocol Contract | WS close code: deliberate client leave (do not reconnect). |
| `CLOSE_KICKED` | `u16` | `4001` | Protocol Contract | WS close code: kicked by server (do not reconnect). |
| `CLOSE_GOING_AWAY` | `u16` | `1001` | Protocol Contract | Close code: server going away (client may reconnect). |
| `CLOSE_REFUSED` | `u16` | `1008` | Protocol Contract | Close code: policy/admission refused. |
| `CLOSE_FAILED` | `u16` | `1011` | Protocol Contract | Close code: internal server failure (client may reconnect). |
| `MAX_PENDING_POSITIONS` | `usize` | `4096` | Safety Guard | Pending voice spatial positions kept before peer joins voice. |
| `MAX_PING_BYTES` | `usize` | `16` | Safety Guard | Max payload bytes in raw ping probe. |
| `GC_INTERVAL_MS` | `u64` | `5_000` | Tuning Knob | Network state garbage collection sweep interval (ms). |
| `FAREWELL_COPIES` | `usize` | `3` | Tuning Knob | Number of redundant disconnect packets sent over UDP. |
| `PROBE_CHECK_MS` | `u64` | `7` | Tuning Knob | Interval for checking due RTT probes (prime/non-harmonic to frame time). |
| `RX_BATCH` | `usize` | `32` | Tuning Knob | UDP `recvmmsg` batch size per poll iteration. |
| `MAX_QUEUED_MESSAGES` | `usize` | `32` | Safety Guard | Messages buffered while simulation finishes seating a peer. |
| `REFUSED_RETRY_MS` | `u64` | `1_000` | Tuning Knob | Pause before retrying after simulation refuses a peer. |
| `UNBOUND_IDLE_TIMEOUT_MS` | `u64` | `10_000` | Safety Guard | Timeout before dropping unauthenticated/unbound connections. |
| `PROBE_GIVE_UP_MS` | `u64` | `10_000` | Tuning Knob | Time before an unanswered WS ping probe is replaced. |
| `RTT_REPORT_INTERVAL_MS` | `u64` | `250` | Tuning Knob | Minimum spacing between RTT reports forwarded to simulation. |
| `NET_MAX_HANDSHAKES` | `usize` | `4_096` | Safety Guard | Max concurrent unfinished encrypted UDP handshakes. |
| `HANDSHAKE_TTL_MS` | `u64` | `10_000` | Safety Guard | Expiry time for unfinished UDP handshakes. |
| `KICK_BAN_MS` | `u64` | `5_000` | Safety Guard | Temporary IP ignore window after a player is kicked. |
| `RTT_WINDOW` | `usize` | `8` | Tuning Knob | Number of recent RTT samples used in peer min-RTT filter. |

---

### 10. [`signaling.rs`](src/signaling.rs) — `engine-signaling`
WebRTC SDP/ICE signaling router quotas and TLS handshake caps.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_HANDSHAKES` | `usize` | `1_024` | Safety Guard | Max concurrent TLS handshakes on signaling HTTP/WS listener. |
| `HANDSHAKE_TIMEOUT` | `Duration` | `10s` | Safety Guard | Timeout before aborting a stalled TLS handshake. |
| `MAX_ID_LEN` | `usize` | `64` | Safety Guard | Longest peer or room ID accepted in signaling messages. |
| `MAX_SIGNAL_BYTES` | `usize` | `64 * 1024` (64 KB) | Safety Guard | Max SDP/ICE signaling payload size. |
| `MAX_SIGNAL_PEERS` | `usize` | `10_000` | Safety Guard | Max concurrent signaling peers tracked. |
| `SERVER_SINK_CAPACITY` | `usize` | `1024` | Safety Guard | Channel capacity for server-side signaling sink. |

---

### 11. [`wasm.rs`](src/wasm.rs) — `engine-wasm`
Wasmtime guest sandbox limits, state sync quotas, and AOI view caps.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `ENV_MODULE` | `&str` | `"env"` | Protocol Contract | WASM import module namespace name. |
| `MAX_NAV_CELLS` | `usize` | `1024 * 1024` (1M) | Safety Guard | Max navigation grid cells loadable from WASM guest. |
| `MAX_METADATA_BYTES` | `usize` | `4 * 1024` (4 KB) | Safety Guard | Max room metadata JSON size. |
| `MAX_PENDING_WEBHOOKS` | `usize` | `32` | Safety Guard | Max concurrent in-flight webhooks per WASM room. |
| `MAX_WEBHOOK_DATA` | `usize` | `64 * 1024` (64 KB) | Safety Guard | Max payload size for a single guest webhook event. |
| `MAX_WEBHOOK_EVENT` | `usize` | `128` | Safety Guard | Max webhook event name length. |
| `MAX_GUEST_READ` | `usize` | `1024 * 1024` (1 MB) | Safety Guard | Max single memory read buffer from guest linear memory. |
| `MAX_OUTBOUND_MESSAGES` | `usize` | `8_192` | Safety Guard | Max outbound messages queued by a room between ticks. |
| `MAX_OUTBOUND_BYTES` | `usize` | `8 * 1024 * 1024` (8 MB) | Safety Guard | Max outbound bytes queued by a room between ticks. |
| `MAX_FIELD_STRING` | `usize` | `16 * 1024` (16 KB) | Safety Guard | Max string length per synced schema field. |
| `MAX_PENDING_REQUESTS` | `usize` | `4_096` | Safety Guard | Max pending per-tick host requests (kicks, voice changes). |
| `MAX_RECONNECT_SECONDS` | `u32` | `3_600` (1 hour) | Safety Guard | Longest seat hold duration a guest room can request. |
| `MAX_ENTITY_FIELDS` | `usize` | `65_536` | Safety Guard | Max synced entity fields a room may hold. |
| `MAX_COLLECTION_ELEMENTS` | `usize` | `65_536` | Safety Guard | Max map entries + array slots a room may hold. |
| `MAX_MAP_KEY` | `usize` | `256` | Safety Guard | Longest synced map key in bytes. |
| `UNRELIABLE_REFRESH_FLUSHES` | `usize` | `60` | Tuning Knob | Flushes interval to refresh unchanged unreliable fields. |
| `FRAME_BYTES` | `usize` | `48 * 1024` (48 KB) | Tuning Knob | Max state frame size before splitting on operation boundaries. |
| `LEAVE_FACTOR` | `f32` | `1.15` | Tuning Knob | AOI hysteresis exit multiplier (15% buffer to prevent boundary flicker). |
| `MAX_EXTENT` | `f32` | `1.0e6` | Safety Guard | Largest world radius and coordinate accepted from a room. |
| `MAX_CELLS_PER_RADIUS` | `f32` | `4.0` | Tuning Knob | Grid cells a radius may span before spatial grid coarsens. |
| `MAX_VIEW_NODES` | `usize` | `4_096` | Safety Guard | Max nodes one player's `StateView` may contain. |
| `MAX_VIEW_CHANGES` | `usize` | `8_192` | Safety Guard | Max view changes queued between two flushes. |

---

### 12. [`webrtc.rs`](src/webrtc.rs) — `engine-webrtc-protocol`
DataChannel / Virtual UDP ARQ windowing, fragmentation, quantization, and ChaCha20-Poly1305 crypto envelope constants.

| Constant | Type | Value | Category | Description |
|---|---|---|---|---|
| `MAX_FRAME` | `usize` | `1200` | Protocol Contract | Maximum MTU frame payload size in bytes. |
| `SEND_WINDOW` | `u16` | `32` | Protocol Contract | Unacked packets in flight (matches 32-bit `AckFrame` SACK bitmask). |
| `MAX_BACKLOG` | `usize` | `1024` | Safety Guard | Packets allowed to wait for window space before link fails. |
| `TIMER_GRANULARITY_MS` | `f64` | `10.0` | Tuning Knob | Minimum ack timer granularity beyond smoothed RTT (ms). |
| `MAX_BACKOFF_MS` | `u64` | `1_000` | Tuning Knob | Exponential retransmission backoff ceiling (ms). |
| `DEFAULT_MAX_RETRIES` | `u8` | `10` | Tuning Knob | Retransmission attempts before declaring a reliable link dead. |
| `HEARTBEAT_NONCE` | `u32` | `u32::MAX` | Protocol Contract | Sentinel ping nonce for automatic keepalive heartbeats. |
| `CLOCK_NONCE` | `u32` | `0xC100_0000` | Protocol Contract | Bitmask prefix for client clock-sync ping probes. |
| `GAP_TIMEOUT_MS` | `u64` | `8_000` | Tuning Knob | Timeout before giving up on an unfillable reliable sequence gap (ms). |
| `MAX_FRAGMENTS` | `u16` | `64` | Safety Guard | Max fragments allowed per fragmented message. |
| `FRAGMENT_TTL_MS` | `u64` | `2_000` | Tuning Knob | TTL for incomplete fragment assemblies (ms). |
| `MAX_PENDING_MESSAGES` | `usize` | `64` | Safety Guard | Max partial fragmented messages kept per sender. |
| `MAX_COMMAND_BYTES` | `usize` | `128` | Safety Guard | Largest single player command payload in bytes. |
| `MAX_COMMANDS_PER_FRAME` | `usize` | `8` | Safety Guard | Max redundant player commands bundled per network frame. |
| `LEN_SCALE` | `f32` | `16.0` | Protocol Contract | Fixed-point `f32 <-> i16` quantization scale for lengths. |
| `ANGLE_SCALE` | `f32` | `32768.0` | Protocol Contract | Fixed-point `f32 <-> i16` quantization scale for angles. |
| `SECURE_HELLO` / `SECURE_WELCOME` / `SECURE_DATA` | `u8` | `12`, `13`, `14` | Protocol Contract | Encrypted UDP handshake and data opcodes. |
| `VERSION` | `u8` | `1` | Protocol Contract | Encrypted UDP envelope protocol version. |
| `KEY_BYTES`, `RANDOM_BYTES`, `MAC_BYTES`, `TAG_BYTES`, `NONCE_BYTES` | `usize` | `32`, `16`, `32`, `16`, `12` | Protocol Contract | ChaCha20-Poly1305 & HMAC-SHA256 cryptographic primitives sizes. |
| `DATA_HEADER_BYTES`, `SECURE_OVERHEAD_BYTES` | `usize` | `9`, `25` | Protocol Contract | Encrypted packet header and AEAD overhead bytes. |
| `HELLO_HEADER_BYTES`, `WELCOME_LEN_BYTES` | `usize` | `20`, `65` | Protocol Contract | Handshake packet sizes. |
| `MAX_TOKEN_BYTES`, `MAX_TICKET_BYTES` | `usize` | `200`, `260` | Protocol Contract | Seat ticket payload and encrypted ticket caps. |
| `REPLAY_WINDOW_SIZE` | `u64` | `128` | Safety Guard | Anti-replay sliding window size in packets. |
| `TICKET_CONTEXT`, `HELLO_CONTEXT`, `WELCOME_CONTEXT` | `&[u8]` | `b"cyg-udp-..."` | Protocol Contract | HKDF domain separation context labels. |

---

## Usage & Verification

Prefer explicit module paths so readers immediately know the owning domain:

```rust
use engine_constants::net::{DEFAULT_MAX_PACKET_BYTES, RTT_SPIKE_THRESHOLD_MS};
use engine_constants::physics::{BONE_HEAD, HEADSHOT_DAMAGE_MULTIPLIER};
use engine_constants::server::{CLOSE_KICKED, DEFAULT_SEAT_TTL_MS};
```

Verify invariants and compile health:

```bash
cargo test -p engine-constants
```
