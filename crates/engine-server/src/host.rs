//! `GameHost` server orchestrator wiring pinned `mio` UDP, pinned `sim` loop, and `axum` signaling.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use engine_bus::Bus;
use engine_config::{GameConfig, SharedConfig, audit_secrets, shared_config};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_net::{MioUdpTransport, MioWsListener, load_tls};
use engine_signaling::{ClientAddr, SignalHub, TlsListener, signaling_router};
use engine_wasm::WasmRuntime;
use engine_webrtc_protocol::secure::UdpSecret;
use rustls::ServerConfig;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::auth::signaling_authorizer;
use crate::error::ServerError;
use crate::matchmake::{MatchmakeState, matchmake_router};
use crate::net::{
    PumpOptions, WebRtcControl, run_mio_udp_pump_with_options, spawn_signaling_bridge,
};
use crate::sim::{SimLoopCtx, run_sim_loop, spawn_watchdog};

/// Turn the configured bind address into a socket address, refusing to guess.
pub(crate) fn resolve_bind(addr: &str, port: u16) -> Result<SocketAddr, ServerError> {
    let trimmed = addr.trim();
    let ip = if trimmed.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        trimmed
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .map_err(|_| ServerError::InvalidBindAddress(addr.to_string()))?
    };
    Ok(SocketAddr::new(ip, port))
}

/// Parses `control.public_ip` (blank counts as unset).
pub(crate) fn parse_public_ip(raw: Option<&str>) -> Result<Option<IpAddr>, ServerError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => s
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse()
            .map(Some)
            .map_err(|_| ServerError::InvalidPublicIp(s.to_string())),
    }
}

/// Resolves on Ctrl+C, or on `SIGTERM` (containers and service managers).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

use engine_constants::server::WEBHOOK_SHUTDOWN_GRACE;

pub struct GameHost {
    pub config: SharedConfig,
    pub bus: Arc<Bus>,
    pub rooms: Arc<RoomRegistry>,
    pub signaling: Arc<SignalHub>,
    pub wasm: Arc<WasmRuntime>,
    pub telemetry: Arc<TickTelemetry>,
    pub supervisor: ThreadSupervisor,
    /// The certificate to serve with, if TLS is on.
    pub tls: Option<Arc<ServerConfig>>,
    /// Seals the credentials of encrypted UDP; new on every start.
    pub udp_secret: UdpSecret,
}

impl GameHost {
    pub fn boot(mut cfg: GameConfig) -> Result<Self, ServerError> {
        cfg.clamp();
        if cfg.auth.required && cfg.auth.jwt_secret.is_empty() {
            return Err(ServerError::AuthSecretMissing);
        }
        let tls = match &cfg.tls {
            off if off.is_off() => None,
            files if files.cert_file.as_os_str().is_empty() => {
                return Err(ServerError::TlsIncomplete);
            }
            files if files.key_file.as_os_str().is_empty() => {
                return Err(ServerError::TlsIncomplete);
            }
            files => Some(load_tls(&files.cert_file, &files.key_file)?),
        };
        if !cfg.webhook.url.is_empty() && crate::webhook::parse_url(&cfg.webhook.url).is_none() {
            return Err(ServerError::InvalidWebhookUrl);
        }
        parse_public_ip(cfg.control.public_ip.as_deref())?;
        let issues = audit_secrets(&cfg);
        if !issues.is_empty() {
            return Err(ServerError::SecurityAudit(issues.len()));
        }

        let wasm = Arc::new(WasmRuntime::new(&cfg)?);
        let rooms = Arc::new(RoomRegistry::new(cfg.max_rooms));
        let bus = Bus::new(4096, 4096);
        let signaling = Arc::new(SignalHub::new());
        let telemetry = Arc::new(TickTelemetry::new());
        let supervisor = ThreadSupervisor::new();

        Ok(Self {
            config: shared_config(cfg),
            bus,
            rooms,
            signaling,
            wasm,
            telemetry,
            supervisor,
            tls,
            udp_secret: UdpSecret::random().ok_or(ServerError::NoRandomness)?,
        })
    }

    pub fn start_simulation(&self, default_module_key: Option<String>) {
        let cfg = self.config.load();
        if cfg.watchdog.enabled {
            spawn_watchdog(
                &self.supervisor,
                self.wasm.clone(),
                cfg.watchdog.epoch_period(),
            );
        }

        let ctx = SimLoopCtx {
            config: self.config.clone(),
            bus: self.bus.clone(),
            rooms: self.rooms.clone(),
            wasm: self.wasm.clone(),
            telemetry: self.telemetry.clone(),
            default_module_key,
            udp_secret: Some(self.udp_secret),
        };

        self.supervisor.spawn_pinned("cyg-sim", 0, move |shutdown| {
            run_sim_loop(ctx, shutdown);
        });
        self.supervisor.mark_thread("cyg-sim", ThreadState::Running);
    }

    /// Bind pinned `mio` UDP hot-plane (`SO_REUSEPORT`) + `axum` signaling and run until Ctrl+C.
    pub async fn serve_until_shutdown(self) -> Result<(), ServerError> {
        let cfg = self.config.load();
        let udp_addr = resolve_bind(&cfg.control.bind_addr, cfg.port)?;
        let http_addr = resolve_bind(&cfg.control.bind_addr, cfg.web_port)?;

        let udp = MioUdpTransport::bind(udp_addr, 1024 * 1024, 1024 * 1024, true)?;
        let bound_udp = udp.local_addr();

        let (webrtc_tx, webrtc_rx) = std::sync::mpsc::channel::<WebRtcControl>();
        let cancel = CancellationToken::new();

        spawn_signaling_bridge(self.signaling.clone(), webrtc_tx, cancel.clone());

        let ws_game_port = if cfg.port == 0 {
            0
        } else {
            cfg.port.saturating_add(1)
        };
        let ws_addr = resolve_bind(&cfg.control.bind_addr, ws_game_port)?;
        let mut ws_listener = MioWsListener::bind(ws_addr)?;
        if let Some(tls) = &self.tls {
            ws_listener = ws_listener.with_tls(tls.clone());
        } else if !ws_addr.ip().is_loopback() {
            warn!("public bind without [tls]: tokens and UDP keys travel unencrypted");
        }
        let bound_ws = ws_listener.local_addr();

        let net_bus = self.bus.clone();
        let net_rooms = self.rooms.clone();
        let options = PumpOptions {
            // Required authentication would be bypassed by ticketless joins.
            require_seat_ticket: cfg.require_seat_ticket || cfg.auth.required,
            limits: cfg.limits,
            udp_secret: Some(self.udp_secret),
            require_udp_encryption: cfg.require_udp_encryption,
            tick_rate: u16::try_from(cfg.tick_rate).unwrap_or(0),
            public_ip: parse_public_ip(cfg.control.public_ip.as_deref())?,
            ..PumpOptions::default()
        };
        self.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
            run_mio_udp_pump_with_options(
                udp,
                net_bus,
                "default".to_string(),
                shutdown,
                Some(webrtc_rx),
                Some(ws_listener),
                Some(net_rooms),
                options,
            );
        });
        self.supervisor.mark_thread("cyg-net-mio", ThreadState::Running);

        let listener = tokio::net::TcpListener::bind(http_addr).await?;
        let bound_http = listener.local_addr()?;
        let mut room_types = cfg.rooms.clone();
        for (key, meta) in self.wasm.all_room_metas() {
            let entry = room_types.entry(key).or_default();
            if entry.filter_by.is_empty() {
                entry.filter_by = meta.filter_by;
            }
            if entry.sort_by.is_empty() {
                entry.sort_by = meta.sort_by;
            }
            if entry.max_clients.is_none() {
                entry.max_clients = meta.max_clients;
            }
        }
        if let Some(default_meta) = self.wasm.room_meta("default") {
            for entry in room_types.values_mut() {
                if entry.filter_by.is_empty() {
                    entry.filter_by = default_meta.filter_by.clone();
                }
                if entry.sort_by.is_empty() {
                    entry.sort_by = default_meta.sort_by.clone();
                }
                if entry.max_clients.is_none() {
                    entry.max_clients = default_meta.max_clients;
                }
            }
        }
        let mm_state = MatchmakeState::new(self.rooms.clone(), cfg.max_clients, bound_ws.port())
            .with_udp_port(bound_udp.port())
            .with_create_limit(
                cfg.control.rate_limit_rps,
                cfg.control.rate_limit_burst,
            )
            .with_address_limits(cfg.limits)
            .with_udp_secret(self.udp_secret)
            .with_predict_wasm(cfg.predict_wasm_url.clone())
            .with_telemetry(self.telemetry.clone())
            .with_room_types(room_types)
            .with_auth(cfg.auth.clone())
            .with_cors_origins(cfg.control.cors_origins.clone());
        self.signaling.set_limits(cfg.limits);
        if cfg.require_seat_ticket || cfg.auth.required {
            self.signaling.require_credentials(signaling_authorizer(
                self.rooms.clone(),
                cfg.auth.jwt_secret.clone(),
            ));
        }
        let app = signaling_router(self.signaling.clone()).merge(matchmake_router(mm_state));

        info!(
            udp = %bound_udp,
            ws_mio = %bound_ws,
            http = %bound_http,
            tick_rate = cfg.tick_rate,
            "CYG Game Server listening (pinned mio UDP+WebRTC+QUIC+WS + pinned sim + HTTP)"
        );

        let webhooks = crate::webhook::spawn(&cfg.webhook, self.bus.clone());
        let backend_ws = crate::backend_ws::spawn(&cfg.backend_ws, self.bus.clone());
        let shutdown_flag = self.supervisor.shutdown_flag();
        let server_cancel = cancel.clone();
        let app = app.into_make_service_with_connect_info::<ClientAddr>();
        let shutdown = async move {
            shutdown_signal().await;
            server_cancel.cancel();
            shutdown_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        };
        match &self.tls {
            Some(tls) => {
                let listener = TlsListener::new(listener, tls.clone(), cfg.limits)?;
                axum::serve(listener, app)
                    .with_graceful_shutdown(shutdown)
                    .await?;
            }
            None => {
                axum::serve(listener, app)
                    .with_graceful_shutdown(shutdown)
                    .await?;
            }
        }

        cancel.cancel();
        self.shutdown();
        if let Some(webhooks) = webhooks {
            webhooks.finish(WEBHOOK_SHUTDOWN_GRACE).await;
        }
        if let Some(backend_ws) = backend_ws {
            backend_ws.finish(WEBHOOK_SHUTDOWN_GRACE).await;
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        self.supervisor.request_shutdown(Some(&self.bus));
        self.supervisor.join_all();
    }
}

#[cfg(test)]
mod public_ip_tests {
    use super::parse_public_ip;

    #[test]
    fn parses_blank_valid_and_invalid() {
        assert_eq!(parse_public_ip(None).unwrap(), None);
        assert_eq!(parse_public_ip(Some("  ")).unwrap(), None);
        assert_eq!(
            parse_public_ip(Some("172.198.56.113")).unwrap(),
            Some("172.198.56.113".parse().unwrap())
        );
        assert_eq!(parse_public_ip(Some("[::1]")).unwrap(), Some("::1".parse().unwrap()));
        assert!(parse_public_ip(Some("not-an-ip")).is_err());
    }
}
