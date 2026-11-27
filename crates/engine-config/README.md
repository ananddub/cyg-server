# `engine-config`

Layered game server and runtime configuration using `figment` + `serde`, supporting TOML files, environment variable overrides, hot-reloading (`arc-swap`), key rotation, and startup secret auditing.

---

## Architecture & Purpose

`engine-config` provides the typed runtime configuration layer on top of compile-time defaults from [`engine-constants`](../engine-constants/README.md). Configs are loaded atomically into `SharedConfig` (`ArcSwap`) so live settings can be hot-reloaded without restarting rooms.

---

## Module Breakdown

| File | Responsibility |
|---|---|
| [`src/lib.rs`](src/lib.rs) | Crate root re-exporting all config schemas and `engine_constants as constants`. |
| [`src/game.rs`](src/game.rs) | Root `GameConfig`, `RoomVariantDef`, `FeaturesConfig`, `Runtime`, `DEV_SEAT_SECRET`. |
| [`src/loader.rs`](src/loader.rs) | Layered TOML + env `Figment` loader (`load_config`, `parse_config`, `SharedConfig`, `reload_shared`). |
| [`src/netcode.rs`](src/netcode.rs) | `NetcodeConfig`, `AoiConfig` (cell size, view radius), `RollbackConfig` (history ticks, interp ms, max rewind). |
| [`src/transports.rs`](src/transports.rs) | `TransportsConfig` and `Lane` settings (UDP, WebSocket, WebRTC, QUIC). |
| [`src/auth.rs`](src/auth.rs) | `AuthConfig` for HS256 JWT verification. |
| [`src/security.rs`](src/security.rs) | Key `Rotation`, `CURRENT_KEY_ID`, `PREVIOUS_KEY_ID`, `audit_secrets`, `constant_time_eq`. |
| [`src/lifecycle.rs`](src/lifecycle.rs) | `LifecycleConfig` (idle room reaping, peer idle timeout, seat hold secs, persistent rooms). |
| [`src/limits.rs`](src/limits.rs) | `LimitsConfig` (max rooms, max players, rate/size limits). |
| [`src/control.rs`](src/control.rs) | `ControlConfig`, `AgonesConfig`, `QuotaConfig`, `QuotaScope`, `SessionConfig`. |
| [`src/maps.rs`](src/maps.rs) | `BootMaps`, `MapAsset`, `MapFormat` for preloaded collision/nav maps. |
| [`src/tls.rs`](src/tls.rs) | `TlsConfig` (cert/key paths). |
| [`src/watchdog.rs`](src/watchdog.rs) | `WatchdogConfig` (WASM epoch interruption enablement, period, and deadline ticks). |
| [`src/webhook.rs`](src/webhook.rs) | `WebhookConfig` (DB hook URLs, HMAC signing secret, timeout). |

---

## Testing

```bash
cargo test -p engine-config
```
