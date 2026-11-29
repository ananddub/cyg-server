//! Benchmarks for `engine-config`: config parsing, clamping, serialization, and security
//! helpers.
//!
//! Benched: parse_config (pure TOML), shared_config, GameConfig::to_toml/clamp/patch_rate_ms,
//! LimitsConfig::counted_address (v4/v6/loopback), QuotaConfig::window, ControlConfig/Lifecycle/
//! Aoi/Rollback/Netcode/Transports/Watchdog/TlsConfig clamps and accessors, Lane::purpose,
//! TransportsConfig::is_enabled, constant_time_eq (equal + unequal), audit_secrets (default +
//! weak secrets).
//!
//! SKIPPED (with reason):
//! - `load_config` / `reload_shared`: read the filesystem and mutate `CYG_*` environment
//!   variables (process-global state — unsafe to touch from parallel criterion benches).
//! - Data-only structs (AuthConfig/AgonesConfig/SessionConfig/MapAsset/RoomVariantDef/
//!   FeaturesConfig fields): no methods to bench.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_config::{
    AoiConfig, ControlConfig, GameConfig, Lane, LifecycleConfig, LimitsConfig, NetcodeConfig,
    QuotaConfig, RollbackConfig, TlsConfig, TransportsConfig, WatchdogConfig, audit_secrets,
    constant_time_eq, parse_config, shared_config,
};

const SAMPLE_TOML: &str = r#"
[game]
room_type = "battle"
patch_rate = 20
max_clients = 64

[limits]
max_pending_per_ip = 8

[control]
quota_scope = "ip"

[lifecycle]
reap_idle_secs = 60

[netcode]
snapshot_rate = 20

[transports]
lanes = ["quic", "websocket"]

[watchdog]
epoch_period_ms = 500
"#;

fn bench_config(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_config");

    // ─── Loader ───────────────────────────────────────────────────────────────
    g.bench_function("parse_config_toml", |b| {
        b.iter(|| black_box(parse_config(SAMPLE_TOML).unwrap()));
    });
    g.bench_function("shared_config_wrap", |b| {
        b.iter(|| black_box(shared_config(GameConfig::default())));
    });

    // ─── GameConfig ───────────────────────────────────────────────────────────
    g.bench_function("game_to_toml", |b| {
        let cfg = GameConfig::default();
        b.iter(|| black_box(cfg.to_toml().unwrap()));
    });
    g.bench_function("game_clamp", |b| {
        b.iter_batched(
            || GameConfig::default(),
            |mut cfg| black_box(cfg.clamp()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("game_patch_rate_ms", |b| {
        let cfg = GameConfig::default();
        b.iter(|| black_box(cfg.patch_rate_ms()));
    });

    // ─── Limits ───────────────────────────────────────────────────────────────
    let limits = LimitsConfig::default();
    let v4 = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7));
    let v6 = IpAddr::V6(Ipv6Addr::new(0x2001, 0xDB8, 0, 0, 0, 0, 0, 0x1234));
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    g.bench_function("counted_address_v4", |b| {
        b.iter(|| black_box(limits.counted_address(black_box(v4))));
    });
    g.bench_function("counted_address_v6_canonicalize", |b| {
        b.iter(|| black_box(limits.counted_address(black_box(v6))));
    });
    g.bench_function("counted_address_loopback_exempt", |b| {
        b.iter(|| black_box(limits.counted_address(black_box(loopback))));
    });

    // ─── Quota / control ──────────────────────────────────────────────────────
    let quota = QuotaConfig::default();
    g.bench_function("quota_window_lookup", |b| {
        b.iter(|| black_box(quota.window(black_box("join"))));
    });
    g.bench_function("control_clamp", |b| {
        b.iter_batched(
            || ControlConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });

    // ─── Subsystem clamps + accessors ─────────────────────────────────────────
    g.bench_function("lifecycle_clamp", |b| {
        b.iter_batched(
            || LifecycleConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    let lifecycle = LifecycleConfig::default();
    g.bench_function("lifecycle_peer_idle", |b| {
        b.iter(|| black_box(lifecycle.peer_idle()));
    });
    g.bench_function("lifecycle_reap_idle", |b| {
        b.iter(|| black_box(lifecycle.reap_idle()));
    });
    g.bench_function("aoi_clamp", |b| {
        b.iter_batched(
            || AoiConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("rollback_clamp", |b| {
        b.iter_batched(
            || RollbackConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("netcode_clamp", |b| {
        b.iter_batched(
            || NetcodeConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("transports_clamp", |b| {
        b.iter_batched(
            || TransportsConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("watchdog_clamp", |b| {
        b.iter_batched(
            || WatchdogConfig::default(),
            |mut c| black_box(c.clamp()),
            BatchSize::SmallInput,
        );
    });
    let watchdog = WatchdogConfig::default();
    g.bench_function("watchdog_epoch_period", |b| {
        b.iter(|| black_box(watchdog.epoch_period()));
    });

    // ─── Transports / TLS ─────────────────────────────────────────────────────
    let transports = TransportsConfig::default();
    g.bench_function("lane_purpose", |b| {
        b.iter(|| black_box(Lane::WebRtc.purpose()));
    });
    g.bench_function("transports_is_enabled", |b| {
        b.iter(|| black_box(transports.is_enabled(black_box(Lane::WebRtc))));
    });
    let tls = TlsConfig::default();
    g.bench_function("tls_is_off", |b| {
        b.iter(|| black_box(tls.is_off()));
    });

    // ─── Security ─────────────────────────────────────────────────────────────
    g.bench_function("constant_time_eq_equal", |b| {
        b.iter(|| black_box(constant_time_eq("same-length-secret-a", "same-length-secret-b")));
    });
    g.bench_function("constant_time_eq_unequal_len", |b| {
        b.iter(|| black_box(constant_time_eq("short", "a-much-longer-string")));
    });
    g.bench_function("audit_secrets_default", |b| {
        let cfg = GameConfig::default();
        b.iter(|| black_box(audit_secrets(&cfg)));
    });
    g.bench_function("audit_secrets_weak_dev", |b| {
        let mut cfg = GameConfig::default();
        cfg.control.dev_mode = true;
        b.iter(|| black_box(audit_secrets(&cfg)));
    });
    g.finish();
}

criterion_group!(benches, bench_config);
criterion_main!(benches);
