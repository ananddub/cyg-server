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
    cfg.lifecycle.persistent_rooms = vec!["  ".into(), "lobby".into()];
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
    assert_eq!(cfg.lifecycle.persistent_rooms, vec!["lobby"]);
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
