use super::*;
use std::path::Path;

// ─── ADVERSARIAL: dev seat secret must never pass a public production audit ──
#[test]
fn adversarial_default_seat_secret_is_rejected_on_public_bind() {
    let mut cfg = GameConfig::default();
    cfg.control.bind_addr = "0.0.0.0:7777".into();
    cfg.control.dev_mode = false;
    let issues = audit_secrets(&cfg);
    assert!(
        issues.iter().any(|i| i.field == "seat_secret"),
        "default seat_secret passed production audit: {issues:?}"
    );
}

#[test]
fn defaults_and_clamping_work() {
    let cfg = parse_config("").expect("empty TOML should yield valid defaults");
    assert_eq!(cfg.name, "cyg-server");
    assert_eq!(cfg.tick_rate, 60);
    assert!(cfg.transports.is_enabled(Lane::WebRtc));
    assert!(cfg.watchdog.enabled);
}

#[test]
fn parses_rooms_and_clamps_extremes() {
    let toml = r#"
        name = "arena-node"
        tick_rate = 999
        patch_rate = 500
        runtime = "assemblyscript"

        [transports]
        lanes = ["udp", "quic", "udp"]
        max_packet_bytes = 50

        [watchdog]
        tick_budget_ms = 10

        [netcode.rollback]
        history_ticks = 32

        [rooms.duo]
        max_clients = 2
        filter_by = ["region", "mode"]
    "#;

    let cfg = parse_config(toml).expect("valid TOML");
    assert_eq!(cfg.name, "arena-node");
    assert_eq!(cfg.runtime, Runtime::AssemblyScript);
    assert_eq!(cfg.tick_rate, 240); // clamped from 999
    assert_eq!(cfg.patch_rate, 240); // clamped to tick_rate
    assert_eq!(cfg.transports.lanes, vec![Lane::Udp, Lane::Quic]); // deduped & sorted
    assert_eq!(cfg.transports.max_packet_bytes, 256); // clamped from 50
    assert_eq!(cfg.watchdog.tick_budget_ms, 250); // clamped from 10
    assert_eq!(cfg.netcode.rollback.history_ticks, 32);

    let duo = cfg.rooms.get("duo").expect("duo room variant");
    assert_eq!(duo.max_clients, Some(2));
    assert_eq!(duo.filter_by, vec!["region", "mode"]);
}

#[test]
fn env_override_takes_precedence() {
    figment::Jail::expect_with(|jail| {
        jail.create_file(
            "config.toml",
            r#"
            name = "from-file"
            tick_rate = 64
            "#,
        )?;
        jail.set_env("CYG_TICK_RATE", "128");
        jail.set_env("CYG_WATCHDOG__ENABLED", "false");

        let cfg = load_config(Some(Path::new("config.toml")))
            .expect("load_config should succeed");

        assert_eq!(cfg.name, "from-file");
        assert_eq!(cfg.tick_rate, 128);
        assert!(!cfg.watchdog.enabled);
        Ok(())
    });
}

#[test]
fn missing_file_returns_clean_error() {
    let err = load_config(Some(Path::new("non_existent_config_12345.toml")))
        .expect_err("missing file should return ConfigError::FileNotFound");

    assert!(matches!(err, ConfigError::FileNotFound(_)));
    assert!(err.to_string().contains("config file not found"));
}

#[test]
fn invalid_toml_returns_figment_error() {
    let err = parse_config("tick_rate = \"not_a_number\"")
        .expect_err("invalid type should return ConfigError::Figment");

    assert!(matches!(err, ConfigError::Figment(_)));
    assert!(err.to_string().contains("failed to parse configuration"));
}

#[test]
fn control_quotas_rotation_and_secret_audit() {
    let mut cfg = GameConfig::default();
    // Loopback bind passes secret audit even with dev secrets
    assert!(audit_secrets(&cfg).is_empty());

    // Public bind with default secrets triggers audit issues
    cfg.control.bind_addr = "0.0.0.0".into();
    let issues = audit_secrets(&cfg);
    assert_eq!(issues.len(), 5);

    // Supplying strong >= 16-char secrets passes audit
    cfg.seat_secret = "super-strong-prod-seat-secret-123".into();
    cfg.control.seat_secret = "super-strong-ctrl-seat-secret-123".into();
    cfg.control.session.signing_key = "super-strong-signing-key-prod-123".into();
    cfg.control.session.refresh_signing_key = "super-strong-refresh-key-prod-123".into();
    cfg.control.session.server_key = "super-strong-server-key-prod-123".into();
    assert!(audit_secrets(&cfg).is_empty());

    // Constant time eq + quota lookup
    assert!(constant_time_eq("abc123", "abc123"));
    assert!(!constant_time_eq("abc123", "abc124"));
    assert_eq!(cfg.control.quotas.window("login").cap, 20);
}

#[test]
fn prod_localhost_bind_allows_dev_defaults_without_audit_failure() {
    let mut cfg = GameConfig::default();
    cfg.control.bind_addr = "127.0.0.1".into();
    cfg.control.dev_mode = true;
    let issues = audit_secrets(&cfg);
    assert!(issues.is_empty(), "localhost dev_mode should pass audit: {issues:?}");
}

#[test]
fn prod_tick_rate_clamping_bounds() {
    assert!(GameConfig::default().tick_rate > 0);
}

#[test]
fn addresses_are_counted_by_host_or_ipv6_subnet() {
    let limits = crate::LimitsConfig::default();
    let count = |text: &str| limits.counted_address(text.parse().unwrap());
    assert_eq!(count("127.0.0.1"), None);
    assert_eq!(count("::1"), None);
    assert_eq!(count("203.0.113.7"), "203.0.113.7".parse().ok());
    assert_eq!(count("::ffff:203.0.113.7"), count("203.0.113.7"));
    assert_eq!(count("2001:db8:1:2:aaaa::1"), count("2001:db8:1:2:bbbb::2"));
    assert_ne!(count("2001:db8:1:2::1"), count("2001:db8:1:3::1"));
}

#[test]
fn mutation_killing_config_clamp_security_tls_and_rates() {
    use std::path::PathBuf;
    use std::time::Duration;
    use crate::transports::Lane;

    // 1. to_toml & patch_rate_ms
    let mut cfg = GameConfig::default();
    cfg.patch_rate = 0;
    assert_eq!(cfg.patch_rate_ms(), 0);
    cfg.patch_rate = 20;
    assert_eq!(cfg.patch_rate_ms(), 50);
    let toml_str = cfg.to_toml().unwrap();
    assert!(toml_str.contains("tick_rate"));

    // 2. GameConfig::clamp delegates to all sub-configs
    cfg.lifecycle.room_max_seconds = u64::MAX;
    cfg.lifecycle.peer_idle_ms = u64::MAX;
    cfg.lifecycle.reap_idle_secs = 0;
    cfg.netcode.aoi.cell_size = 0.0;
    cfg.netcode.aoi.view_radius = 99_999.0;
    cfg.netcode.rollback.history_ticks = 0;
    cfg.netcode.rollback.max_rewind_ms = 99_999;
    cfg.webhook.timeout_ms = 1;
    cfg.webhook.max_in_flight = 99_999;
    cfg.control.workers = 0;
    cfg.clamp();

    assert!(cfg.lifecycle.room_max_seconds < u64::MAX);
    assert_eq!(cfg.lifecycle.peer_idle(), Duration::from_millis(10 * 60 * 1000));
    assert_eq!(cfg.lifecycle.reap_idle(), Duration::from_secs(1));
    assert_eq!(cfg.netcode.aoi.cell_size, 1.0);
    assert_eq!(cfg.netcode.aoi.view_radius, 16_384.0);
    assert_eq!(cfg.netcode.rollback.history_ticks, 1);
    assert_eq!(cfg.netcode.rollback.max_rewind_ms, 2_000);
    assert_eq!(cfg.webhook.timeout_ms, 100);
    assert_eq!(cfg.webhook.max_in_flight, 1024);
    assert_eq!(cfg.control.workers, 1);

    // 3. WatchdogConfig::epoch_period
    cfg.watchdog.tick_budget_ms = 1000;
    cfg.watchdog.epoch_deadline_ticks = 4;
    assert_eq!(cfg.watchdog.epoch_period(), Duration::from_micros(250_000));

    // 4. TlsConfig::is_off
    let mut tls = crate::TlsConfig::default();
    assert!(tls.is_off());
    tls.cert_file = PathBuf::from("cert.pem");
    assert!(!tls.is_off());
    tls.key_file = PathBuf::from("key.pem");
    assert!(!tls.is_off());

    // 5. TransportsConfig::is_enabled & Lane::purpose
    assert!(cfg.transports.is_enabled(Lane::Udp));
    assert!(!cfg.transports.is_enabled(Lane::Quic));
    for lane in [Lane::WebRtc, Lane::WebSocket, Lane::Udp, Lane::Quic] {
        let p = lane.purpose();
        assert!(!p.is_empty() && p != "xyzzy");
    }

    // 6. Security: loopback bind & 16-char boundary
    let mut sec_cfg = GameConfig::default();
    sec_cfg.control.dev_mode = false;
    sec_cfg.control.bind_addr = "localhost".into();
    assert!(audit_secrets(&sec_cfg).is_empty());

    sec_cfg.control.bind_addr = "0.0.0.0".into();
    // 16 chars strong key passes, 15 chars weak key fails
    sec_cfg.seat_secret = "1234567890123456".into();
    sec_cfg.control.seat_secret = "1234567890123456".into();
    sec_cfg.control.session.signing_key = "1234567890123456".into();
    sec_cfg.control.session.refresh_signing_key = "1234567890123456".into();
    sec_cfg.control.session.server_key = "1234567890123456".into();
    assert!(audit_secrets(&sec_cfg).is_empty());

    sec_cfg.seat_secret = "123456789012345".into(); // 15 chars
    assert!(!audit_secrets(&sec_cfg).is_empty());

    // 7. BackendWsConfig defaults, clamp, TOML roundtrip, and security checks
    let mut bws = crate::BackendWsConfig::default();
    assert!(!bws.enabled());
    assert_eq!(bws.reconnect_min_ms, 250);
    assert_eq!(bws.reconnect_max_ms, 15_000);
    assert_eq!(bws.outbox_cap, 8_192);
    assert_eq!(bws.outbox_max_bytes, 16_777_216);
    assert_eq!(bws.outbox_ttl_ms, 300_000);
    assert_eq!(bws.ack_timeout_ms, 10_000);
    assert_eq!(bws.ack_every, 32);
    assert_eq!(bws.ack_delay_ms, 20);
    assert_eq!(bws.replay_inbox_window, 4_096);
    assert_eq!(bws.max_inbound_per_tick, 256);

    bws.reconnect_min_ms = 1;
    bws.reconnect_max_ms = 10;
    bws.heartbeat_ms = 500;
    bws.heartbeat_timeout_ms = 100;
    bws.outbox_cap = 2;
    bws.ack_every = 0;
    bws.max_inbound_per_tick = 99_999;
    bws.clamp();
    assert_eq!(bws.reconnect_min_ms, 50);
    assert_eq!(bws.reconnect_max_ms, 50);
    assert_eq!(bws.heartbeat_ms, 1_000);
    assert_eq!(bws.heartbeat_timeout_ms, 2_000);
    assert_eq!(bws.outbox_cap, 16);
    assert_eq!(bws.ack_every, 1);
    assert_eq!(bws.max_inbound_per_tick, 4_096);

    let toml_str = r#"
[backend_ws]
url = "wss://backend.example.com/cyg"
secret = "0123456789abcdef"
server_id = "gs-eu-1"
outbox_cap = 1024
"#;
    let parsed: GameConfig = toml::from_str(toml_str).unwrap();
    assert!(parsed.backend_ws.enabled());
    assert_eq!(parsed.backend_ws.server_id, "gs-eu-1");
    assert_eq!(parsed.backend_ws.outbox_cap, 1024);

    let mut sec_bws = GameConfig::default();
    sec_bws.control.dev_mode = false;
    sec_bws.control.bind_addr = "0.0.0.0".into();
    sec_bws.seat_secret = "1234567890123456".into();
    sec_bws.control.seat_secret = "1234567890123456".into();
    sec_bws.control.session.signing_key = "1234567890123456".into();
    sec_bws.control.session.refresh_signing_key = "1234567890123456".into();
    sec_bws.control.session.server_key = "1234567890123456".into();
    sec_bws.backend_ws.url = "ws://127.0.0.1:9000/cyg".into();
    sec_bws.backend_ws.secret = "short".into();
    let issues = audit_secrets(&sec_bws);
    assert!(issues.iter().any(|i| i.field == "backend_ws.secret"));

    sec_bws.backend_ws.secret = "1234567890123456".into();
    assert!(audit_secrets(&sec_bws).is_empty());

    sec_bws.backend_ws.url = "ws://remote.example.com/cyg".into();
    let issues = audit_secrets(&sec_bws);
    assert!(issues.iter().any(|i| i.field == "backend_ws.url"));
}

// ─── Extended edge-case, roundtrip, security and property tests ──────────────

fn strong_public_cfg() -> GameConfig {
    let mut cfg = GameConfig::default();
    cfg.control.bind_addr = "0.0.0.0".into();
    let s = "0123456789abcdef";
    cfg.seat_secret = s.into();
    cfg.control.seat_secret = s.into();
    cfg.control.session.signing_key = s.into();
    cfg.control.session.refresh_signing_key = s.into();
    cfg.control.session.server_key = s.into();
    cfg
}

#[test]
fn toml_roundtrip_default_is_lossless() {
    let cfg = GameConfig::default();
    let text = cfg.to_toml().unwrap();
    let back: GameConfig = toml::from_str(&text).unwrap();
    assert_eq!(cfg, back);
    // Default must already be inside clamp bounds (clamp is idempotent on defaults).
    let mut clamped = cfg.clone();
    clamped.clamp();
    assert_eq!(cfg, clamped);
    assert_eq!(parse_config(&text).unwrap(), cfg);
}

#[test]
fn toml_roundtrip_customised_config() {
    let mut cfg = GameConfig::default();
    cfg.name = "x".into();
    cfg.runtime = Runtime::CSharp;
    cfg.transports.lanes = vec![Lane::Quic, Lane::Udp];
    cfg.rooms.insert(
        "duo".into(),
        RoomVariantDef { max_clients: Some(2), sort_by: vec!["clients:desc".into()], ..Default::default() },
    );
    cfg.clamp();
    let back = parse_config(&cfg.to_toml().unwrap()).unwrap();
    assert_eq!(cfg, back);
}

#[test]
fn unknown_and_removed_keys_are_ignored() {
    let cfg = parse_config("tick_stagger = 4\n[rotation]\nsigning_key_id='x'\n[lifecycle]\npersistent_rooms=['a']").unwrap();
    assert_eq!(cfg, parse_config("").unwrap());
}

#[test]
fn wrong_types_are_rejected() {
    for bad in ["tick_rate = \"fast\"", "port = 70000", "tick_rate = -1", "[transports]\nlanes = [\"carrier_pigeon\"]", "runtime = \"cobol\""] {
        assert!(parse_config(bad).is_err(), "accepted: {bad}");
    }
}

#[test]
fn enum_aliases_and_strum_parse() {
    use std::str::FromStr;
    for (alias, want) in [("rs", Runtime::Rust), ("ts", Runtime::AssemblyScript), ("c++", Runtime::Cpp), ("cs", Runtime::CSharp), ("lua", Runtime::Lua)] {
        let cfg = parse_config(&format!("runtime = \"{alias}\"")).unwrap();
        assert_eq!(cfg.runtime, want);
    }
    assert_eq!(Runtime::from_str("CSHARP").unwrap(), Runtime::CSharp);
    assert_eq!(Runtime::CSharp.to_string(), "csharp");
    assert_eq!(Lane::from_str("WebSocket").unwrap(), Lane::WebSocket);
    assert_eq!(Lane::WebRtc.to_string(), "webrtc");
    let cfg = parse_config("[transports]\nlanes = [\"ws\", \"webtransport\", \"native_udp\", \"webrtc\"]").unwrap();
    assert_eq!(cfg.transports.lanes, vec![Lane::WebRtc, Lane::WebSocket, Lane::Udp, Lane::Quic]);
}

#[test]
fn clamp_lower_and_upper_bounds_exact() {
    let lo = parse_config(
        "tick_rate=0\nmax_clients=0\nmax_rooms=0\nmax_messages_per_second=0\nwasm_max_memory_mb=0\npatch_rate=1\nname='   '",
    )
    .unwrap();
    assert_eq!((lo.tick_rate, lo.max_clients, lo.max_rooms, lo.max_messages_per_second, lo.wasm_max_memory_mb), (10, 1, 1, 10, 1));
    assert_eq!(lo.name, "cyg-server");
    let hi = parse_config(
        "tick_rate=4000000000\nmax_clients=4000000000\nmax_rooms=4000000000\nmax_messages_per_second=4000000000\nwasm_max_memory_mb=4000000000",
    )
    .unwrap();
    assert_eq!((hi.tick_rate, hi.max_clients, hi.max_rooms, hi.max_messages_per_second, hi.wasm_max_memory_mb), (240, 10_000, 100_000, 10_000, 4096));
}

#[test]
fn patch_rate_clamped_to_tick_rate_and_ms_never_divides_by_zero() {
    let cfg = parse_config("tick_rate=30\npatch_rate=1000").unwrap();
    assert_eq!(cfg.patch_rate, 30);
    assert_eq!(cfg.patch_rate_ms(), 33);
    let mut c = GameConfig::default();
    c.patch_rate = 0;
    assert_eq!(c.patch_rate_ms(), 0);
}

#[test]
fn room_variants_are_clamped() {
    let cfg = parse_config("[rooms.a]\nmax_clients=0\ntick_rate=1\n[rooms.b]\nmax_clients=99999\ntick_rate=9999\n[rooms.c]").unwrap();
    assert_eq!((cfg.rooms["a"].max_clients, cfg.rooms["a"].tick_rate), (Some(1), Some(10)));
    assert_eq!((cfg.rooms["b"].max_clients, cfg.rooms["b"].tick_rate), (Some(10_000), Some(240)));
    assert_eq!((cfg.rooms["c"].max_clients, cfg.rooms["c"].tick_rate), (None, None));
}

#[test]
fn room_variant_options_accept_arbitrary_json_values() {
    let cfg = parse_config("[rooms.x.options]\nmode='ctf'\nn=3\nflag=true").unwrap();
    assert_eq!(cfg.rooms["x"].options["mode"], serde_json::json!("ctf"));
    assert_eq!(cfg.rooms["x"].options["n"], serde_json::json!(3));
}

#[test]
fn lifecycle_bounds() {
    let mut l = crate::LifecycleConfig::default();
    assert_eq!((l.room_max_seconds, l.reap_idle_secs, l.peer_idle_ms, l.seat_hold_secs), (0, 30, 3_000, 120));
    l.reap_idle_secs = 0;
    l.seat_hold_secs = 0;
    l.peer_idle_ms = 0;
    l.clamp();
    assert_eq!((l.reap_idle_secs, l.seat_hold_secs, l.peer_idle_ms), (1, 1, 250));
    l.room_max_seconds = u64::MAX;
    l.reap_idle_secs = u64::MAX;
    l.seat_hold_secs = u64::MAX;
    l.clamp();
    let max = engine_constants::config::MAX_WINDOW_SECONDS;
    assert_eq!((l.room_max_seconds, l.reap_idle_secs, l.seat_hold_secs), (max, max, max));
}

#[test]
fn watchdog_bounds_and_epoch_period_floor() {
    let mut w = crate::WatchdogConfig { tick_budget_ms: 0, epoch_deadline_ticks: 0, ..Default::default() };
    w.clamp();
    assert_eq!((w.tick_budget_ms, w.epoch_deadline_ticks), (250, 1));
    w.tick_budget_ms = u64::MAX;
    w.epoch_deadline_ticks = u64::MAX;
    w.clamp();
    assert_eq!((w.tick_budget_ms, w.epoch_deadline_ticks), (60_000, 64));
    // unclamped extremes must not panic and keep the 1ms floor
    let raw = crate::WatchdogConfig { tick_budget_ms: u64::MAX, epoch_deadline_ticks: 0, ..Default::default() };
    let _ = raw.epoch_period();
    let tiny = crate::WatchdogConfig { tick_budget_ms: 1, epoch_deadline_ticks: 64, ..Default::default() };
    assert_eq!(tiny.epoch_period(), std::time::Duration::from_millis(1));
}

#[test]
fn netcode_clamps_and_defaults() {
    let d = crate::NetcodeConfig::default();
    assert!(!d.aoi.enabled && d.rollback.enabled);
    assert_eq!((d.rollback.history_ticks, d.rollback.max_view_delay_ms, d.rollback.max_rewind_ms), (64, 200, 500));
    let mut n = d;
    n.rollback.history_ticks = u32::MAX;
    n.rollback.interpolation_ms = u32::MAX;
    n.rollback.max_view_delay_ms = u32::MAX;
    n.aoi.cell_size = f32::MAX;
    n.aoi.view_radius = -5.0;
    n.clamp();
    assert_eq!((n.rollback.history_ticks, n.rollback.interpolation_ms, n.rollback.max_view_delay_ms), (256, 1_000, 1_000));
    assert_eq!((n.aoi.cell_size, n.aoi.view_radius), (4096.0, 1.0));
}

#[test]
fn transports_clamp_dedups_and_bounds_packet() {
    let mut t = crate::TransportsConfig { lanes: vec![Lane::Quic, Lane::Udp, Lane::Quic, Lane::Udp], max_packet_bytes: usize::MAX };
    t.clamp();
    assert_eq!(t.lanes, vec![Lane::Udp, Lane::Quic]);
    assert_eq!(t.max_packet_bytes, 65_507);
    let d = crate::TransportsConfig::default();
    assert_eq!(d.max_packet_bytes, 1200);
    assert!(!d.is_enabled(Lane::Quic));
}

#[test]
fn control_clamp_bounds() {
    let mut c = crate::ControlConfig { workers: usize::MAX, seat_ttl_secs: 0, ..Default::default() };
    c.clamp();
    assert_eq!((c.workers, c.seat_ttl_secs), (128, 5));
    c.seat_ttl_secs = u64::MAX;
    c.clamp();
    assert_eq!(c.seat_ttl_secs, 3600);
}

#[test]
fn quota_window_falls_back() {
    let q = crate::QuotaConfig::default();
    assert_eq!(q.window("login"), crate::QuotaScope { cap: 20, period_secs: 300 });
    assert_eq!(q.window("nope"), q.fallback);
    assert_eq!(q.window("nope"), crate::QuotaScope { cap: 60, period_secs: 60 });
}

#[test]
fn secure_defaults() {
    let d = GameConfig::default();
    assert_eq!(d.control.bind_addr, "127.0.0.1");
    assert!(!d.control.dev_mode);
    assert!(d.auth.jwt_secret.is_empty() && !d.auth.required);
    assert!(!d.backend_ws.enabled());
    assert!(d.webhook.url.is_empty());
    assert!(d.tls.is_off());
    assert!(d.limits.exempt_loopback);
    assert!(!d.control.agones.enabled);
    assert_eq!(d.seat_secret, DEV_SEAT_SECRET);
}

#[test]
fn webhook_defaults_and_clamp() {
    let mut w = crate::WebhookConfig::default();
    assert_eq!((w.timeout_ms, w.max_in_flight), (5000, 64));
    w.timeout_ms = u64::MAX;
    w.max_in_flight = 0;
    w.clamp();
    assert_eq!((w.timeout_ms, w.max_in_flight), (60_000, 1));
}

#[test]
fn backend_ws_clamp_upper_bounds_and_ordering() {
    let mut b = crate::BackendWsConfig {
        reconnect_min_ms: u64::MAX,
        reconnect_max_ms: 0,
        heartbeat_ms: u64::MAX,
        heartbeat_timeout_ms: 0,
        connect_timeout_ms: u64::MAX,
        max_frame_bytes: usize::MAX,
        outbox_cap: usize::MAX,
        outbox_max_bytes: usize::MAX,
        outbox_ttl_ms: u64::MAX,
        ack_timeout_ms: u64::MAX,
        ack_every: usize::MAX,
        ack_delay_ms: u64::MAX,
        replay_inbox_window: usize::MAX,
        max_inbound_per_tick: 0,
        ..Default::default()
    };
    b.clamp();
    assert!(b.reconnect_min_ms <= b.reconnect_max_ms);
    assert!(b.heartbeat_timeout_ms >= b.heartbeat_ms * 2);
    assert_eq!((b.max_frame_bytes, b.outbox_cap, b.outbox_max_bytes), (4 << 20, 65_536, 256 << 20));
    assert_eq!((b.max_inbound_per_tick, b.ack_every, b.ack_delay_ms, b.replay_inbox_window), (1, 1024, 5_000, 65_536));
}

#[test]
fn audit_boundaries_and_placeholders() {
    // loopback with port, ipv6, mapped, case-insensitive localhost: all exempt
    for addr in ["127.0.0.1", "127.0.0.1:8080", "127.5.5.5", "::1", "[::1]:80", "LOCALHOST", " localhost ", "::ffff:127.0.0.1"] {
        let mut c = GameConfig::default();
        c.control.bind_addr = addr.into();
        assert!(audit_secrets(&c).is_empty(), "{addr} should be loopback");
    }
    // everything else is audited (fail closed), including junk
    for addr in ["0.0.0.0", "0.0.0.0:7777", "::", "10.0.0.1", "example.com", "", "127.0.0.1.evil.com", "localhost.evil.com"] {
        let mut c = GameConfig::default();
        c.control.bind_addr = addr.into();
        assert_eq!(audit_secrets(&c).len(), 5, "{addr} should be audited");
    }
    // dev_mode overrides
    let mut c = GameConfig::default();
    c.control.bind_addr = "0.0.0.0".into();
    c.control.dev_mode = true;
    assert!(audit_secrets(&c).is_empty());
    // strong passes, each placeholder flagged individually
    assert!(audit_secrets(&strong_public_cfg()).is_empty());
    for ph in [DEV_SEAT_SECRET, "defaultsigningkey", "defaultrefreshsigningkey", "defaultkey", "                    ", "short"] {
        let mut c = strong_public_cfg();
        c.control.session.server_key = ph.into();
        let issues = audit_secrets(&c);
        assert_eq!(issues.len(), 1, "{ph:?}");
        assert_eq!(issues[0].field, "control.session.server_key");
    }
    // whitespace padding cannot satisfy the length rule
    let mut c = strong_public_cfg();
    c.seat_secret = "  short       ".into();
    assert_eq!(audit_secrets(&c)[0].field, "seat_secret");
}

#[test]
fn audit_jwt_webhook_backend_ws() {
    let mut c = strong_public_cfg();
    c.auth.jwt_secret = "weak".into();
    assert!(audit_secrets(&c).iter().any(|i| i.field == "auth.jwt_secret"));
    c.auth.jwt_secret = "0123456789abcdef0".into();
    assert!(audit_secrets(&c).is_empty());

    c.webhook.url = "https://hook.example.com".into();
    c.webhook.secret = String::new();
    assert!(audit_secrets(&c).iter().any(|i| i.field == "webhook.secret"));
    c.webhook.secret = "0123456789abcdef".into();
    assert!(audit_secrets(&c).is_empty());

    c.backend_ws.url = "wss://b.example.com".into();
    c.backend_ws.secret = "0123456789abcdef".into();
    assert!(audit_secrets(&c).is_empty(), "wss to remote is fine");
    for (url, bad) in [
        ("ws://127.0.0.1:9000/x", false),
        ("ws://localhost/x", false),
        ("ws://[::1]:9000/x", false),
        ("ws://example.com/x", true),
        ("ws://127.0.0.1@evil.example/x", true),
        ("ws://localhost.evil.com/x", true),
        ("  ws://10.0.0.5", true),
    ] {
        c.backend_ws.url = url.into();
        let flagged = audit_secrets(&c).iter().any(|i| i.field == "backend_ws.url");
        assert_eq!(flagged, bad, "{url}");
    }
}

#[test]
fn constant_time_eq_edges() {
    assert!(constant_time_eq("", ""));
    assert!(!constant_time_eq("", "a"));
    assert!(!constant_time_eq("a", "ab"));
    assert!(!constant_time_eq("abc", "abd"));
    assert!(!constant_time_eq("\u{e9}", "e\u{301}"));
}

#[test]
fn tls_requires_both_or_neither_is_off_semantics() {
    let t = crate::TlsConfig { cert_file: "c.pem".into(), key_file: Default::default() };
    assert!(!t.is_off());
    let t: crate::TlsConfig = toml::from_str("cert_file='a'\nkey_file='b'").unwrap();
    assert!(!t.is_off());
}

#[test]
fn limits_counting_edge_cases() {
    let strict = crate::LimitsConfig { exempt_loopback: false, ..Default::default() };
    assert!(strict.counted_address("127.0.0.1".parse().unwrap()).is_some());
    assert_eq!(strict.counted_address("::1".parse().unwrap()), Some("::".parse().unwrap()));
    let unlimited = crate::LimitsConfig::default();
    assert_eq!(unlimited.connections_per_ip, 64);
    assert_eq!(unlimited.counted_address("2001:db8:1:2:ffff:ffff:ffff:ffff".parse().unwrap()), Some("2001:db8:1:2::".parse().unwrap()));
}

#[test]
fn shared_config_hot_reload_swaps_atomically() {
    figment::Jail::expect_with(|jail| {
        jail.create_file("c.toml", "tick_rate = 30")?;
        let shared = crate::shared_config(GameConfig::default());
        assert_eq!(shared.load().tick_rate, 60);
        crate::reload_shared(&shared, Some(Path::new("c.toml"))).unwrap();
        assert_eq!(shared.load().tick_rate, 30);
        // failed reload keeps the previous value
        assert!(crate::reload_shared(&shared, Some(Path::new("missing.toml"))).is_err());
        jail.create_file("bad.toml", "tick_rate = [")?;
        assert!(crate::reload_shared(&shared, Some(Path::new("bad.toml"))).is_err());
        assert_eq!(shared.load().tick_rate, 30);
        Ok(())
    });
}

#[test]
fn env_nested_override_is_clamped() {
    figment::Jail::expect_with(|jail| {
        jail.set_env("CYG_TICK_RATE", "100000");
        jail.set_env("CYG_NETCODE__ROLLBACK__HISTORY_TICKS", "9999");
        let cfg = load_config(None).unwrap();
        assert_eq!(cfg.tick_rate, 240);
        assert_eq!(cfg.netcode.rollback.history_ticks, 256);
        Ok(())
    });
}

#[test]
fn bolero_clamp_is_idempotent_and_in_bounds() {
    bolero::check!().with_type::<(u32, u32, u32, u32, u64, u64, u64, usize, usize)>().for_each(
        |&(tick, patch, clients, rooms, a, b, c, d, e)| {
            let mut cfg = GameConfig::default();
            cfg.tick_rate = tick;
            cfg.patch_rate = patch;
            cfg.max_clients = clients;
            cfg.max_rooms = rooms;
            cfg.lifecycle.peer_idle_ms = a;
            cfg.lifecycle.reap_idle_secs = b;
            cfg.watchdog.tick_budget_ms = c;
            cfg.backend_ws.outbox_cap = d;
            cfg.control.workers = e;
            cfg.clamp();
            assert!((10..=240).contains(&cfg.tick_rate));
            assert!(cfg.patch_rate <= cfg.tick_rate);
            assert!((1..=10_000).contains(&cfg.max_clients));
            assert!((1..=100_000).contains(&cfg.max_rooms));
            assert!((250..=600_000).contains(&cfg.lifecycle.peer_idle_ms));
            assert!((250..=60_000).contains(&cfg.watchdog.tick_budget_ms));
            assert!((16..=65_536).contains(&cfg.backend_ws.outbox_cap));
            assert!((1..=128).contains(&cfg.control.workers));
            let once = cfg.clone();
            cfg.clamp();
            assert_eq!(once, cfg, "clamp must be idempotent");
        },
    );
}

#[test]
fn bolero_backend_ws_invariants() {
    bolero::check!().with_type::<(u64, u64, u64, u64)>().for_each(|&(rmin, rmax, hb, hbt)| {
        let mut b = crate::BackendWsConfig {
            reconnect_min_ms: rmin,
            reconnect_max_ms: rmax,
            heartbeat_ms: hb,
            heartbeat_timeout_ms: hbt,
            ..Default::default()
        };
        b.clamp();
        assert!(b.reconnect_min_ms <= b.reconnect_max_ms);
        assert!(b.heartbeat_timeout_ms >= 2 * b.heartbeat_ms);
    });
}

#[test]
fn bolero_constant_time_eq_matches_eq() {
    bolero::check!().with_type::<(String, String)>().for_each(|(a, b)| {
        assert_eq!(constant_time_eq(a, b), a == b);
        assert!(constant_time_eq(a, a));
    });
}

#[test]
fn bolero_audit_never_panics_and_loopback_is_exempt() {
    bolero::check!().with_type::<(String, String, String)>().for_each(|(bind, url, secret)| {
        let mut c = GameConfig::default();
        c.control.bind_addr = bind.clone();
        c.backend_ws.url = url.clone();
        c.backend_ws.secret = secret.clone();
        c.webhook.url = url.clone();
        c.webhook.secret = secret.clone();
        c.auth.jwt_secret = secret.clone();
        let _ = audit_secrets(&c);
        c.control.bind_addr = "127.0.0.1".into();
        assert!(audit_secrets(&c).is_empty());
    });
}

#[test]
fn bolero_counted_address_v6_same_slash64() {
    bolero::check!().with_type::<(u128, u64)>().for_each(|&(base, low)| {
        let l = crate::LimitsConfig { exempt_loopback: false, ..Default::default() };
        let a = std::net::Ipv6Addr::from_bits(base);
        let b = std::net::Ipv6Addr::from_bits((base & !u128::from(u64::MAX)) | u128::from(low));
        if a.to_canonical() == std::net::IpAddr::V6(a) && b.to_canonical() == std::net::IpAddr::V6(b) {
            assert_eq!(l.counted_address(a.into()), l.counted_address(b.into()));
        }
    });
}
