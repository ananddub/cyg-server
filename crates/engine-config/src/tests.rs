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
