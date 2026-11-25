//! `GameHost` server orchestrator wiring pinned `mio` UDP, pinned `sim` loop, and `axum` signaling.

use std::net::SocketAddr;
use std::sync::Arc;

use engine_bus::Bus;
use engine_config::{GameConfig, SharedConfig, audit_secrets, shared_config};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_net::MioUdpTransport;
use engine_signaling::{SignalHub, signaling_router};
use engine_wasm::WasmRuntime;
use tokio_util::sync::CancellationToken;
use tracing::info;

use crate::error::ServerError;
use crate::matchmake::{MatchmakeState, matchmake_router};
use crate::net::{
    WebRtcControl, WsPeers, run_mio_udp_pump_with_bridges, spawn_signaling_bridge,
    spawn_ws_bridge, ws_upgrade_router,
};
use crate::sim::{SimLoopCtx, run_sim_loop, spawn_watchdog};

pub struct GameHost {
    pub config: SharedConfig,
    pub bus: Arc<Bus>,
    pub rooms: Arc<RoomRegistry>,
    pub signaling: Arc<SignalHub>,
    pub wasm: Arc<WasmRuntime>,
    pub telemetry: Arc<TickTelemetry>,
    pub supervisor: ThreadSupervisor,
}

impl GameHost {
    pub fn boot(mut cfg: GameConfig) -> Result<Self, ServerError> {
        cfg.clamp();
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
        };

        self.supervisor.spawn_pinned("cyg-sim", 0, move |shutdown| {
            run_sim_loop(ctx, shutdown);
        });
        self.supervisor.mark_thread("cyg-sim", ThreadState::Running);
    }

    /// Bind pinned `mio` UDP hot-plane (`SO_REUSEPORT`) + `axum` signaling and run until Ctrl+C.
    pub async fn serve_until_shutdown(self) -> Result<(), ServerError> {
        let cfg = self.config.load();
        let udp_addr: SocketAddr = format!("{}:{}", cfg.control.bind_addr, cfg.port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], cfg.port)));
        let http_addr: SocketAddr = format!("{}:{}", cfg.control.bind_addr, cfg.web_port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], cfg.web_port)));

        let udp = MioUdpTransport::bind(udp_addr, 1024 * 1024, 1024 * 1024, true)?;
        let bound_udp = udp.local_addr();

        let (webrtc_tx, webrtc_rx) = std::sync::mpsc::channel::<WebRtcControl>();
        let ws_peers: WsPeers = Arc::new(scc::HashMap::new());
        let cancel = CancellationToken::new();

        spawn_signaling_bridge(self.signaling.clone(), webrtc_tx, cancel.clone());

        let ws_game_port = if cfg.port == 0 {
            0
        } else {
            cfg.port.saturating_add(1)
        };
        let ws_addr: SocketAddr = format!("{}:{}", cfg.control.bind_addr, ws_game_port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], ws_game_port)));
        let ws_listener = tokio::net::TcpListener::bind(ws_addr).await?;
        let bound_ws = ws_listener.local_addr()?;
        spawn_ws_bridge(ws_listener, self.bus.clone(), ws_peers.clone(), cancel.clone());

        let net_bus = self.bus.clone();
        let pump_ws_peers = ws_peers.clone();
        self.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
            run_mio_udp_pump_with_bridges(
                udp,
                net_bus,
                "default".to_string(),
                shutdown,
                Some(webrtc_rx),
                Some(pump_ws_peers),
            );
        });
        self.supervisor.mark_thread("cyg-net-mio", ThreadState::Running);

        let listener = tokio::net::TcpListener::bind(http_addr).await?;
        let mm_state = MatchmakeState::new(self.rooms.clone(), cfg.max_clients, bound_ws.port());
        let app = signaling_router(self.signaling.clone())
            .merge(matchmake_router(mm_state))
            .merge(ws_upgrade_router(
                self.bus.clone(),
                self.rooms.clone(),
                ws_peers,
                cancel.clone(),
            ));

        info!(
            udp = %bound_udp,
            ws_game = %bound_ws,
            signaling = %listener.local_addr()?,
            tick_rate = cfg.tick_rate,
            "CYG Game Server listening (pinned mio UDP + pinned sim + WebRTC/QUIC/WS)"
        );

        let shutdown_flag = self.supervisor.shutdown_flag();
        let server_cancel = cancel.clone();
        let server_fut = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            server_cancel.cancel();
            shutdown_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });

        server_fut.await?;
        cancel.cancel();
        self.shutdown();
        Ok(())
    }

    pub fn shutdown(&self) {
        self.supervisor.request_shutdown(Some(&self.bus));
        self.supervisor.join_all();
    }
}
