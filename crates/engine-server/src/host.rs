//! `GameHost` server orchestrator wiring all engine crates together.

use std::net::SocketAddr;
use std::sync::Arc;

use engine_bus::Bus;
use engine_config::{GameConfig, SharedConfig, audit_secrets, shared_config};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_net::{PeerRegistry, UdpTransport};
use engine_signaling::{SignalHub, signaling_router};
use engine_wasm::WasmRuntime;
use tracing::info;

use crate::error::ServerError;
use crate::net_pump::run_udp_pump;
use crate::sim::{SimLoopCtx, run_sim_loop, spawn_watchdog};

pub struct GameHost {
    pub config: SharedConfig,
    pub bus: Arc<Bus>,
    pub rooms: Arc<RoomRegistry>,
    pub peers: Arc<PeerRegistry>,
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
        let peers = Arc::new(PeerRegistry::new());
        let signaling = Arc::new(SignalHub::new());
        let telemetry = Arc::new(TickTelemetry::new());
        let supervisor = ThreadSupervisor::new();

        Ok(Self {
            config: shared_config(cfg),
            bus,
            rooms,
            peers,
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

        self.supervisor.spawn("cyg-sim", move |shutdown| {
            run_sim_loop(ctx, shutdown);
        });
        self.supervisor.mark_thread("cyg-sim", ThreadState::Running);
    }

    /// Bind HTTP/WebSocket signaling + UDP game port and run until Ctrl+C.
    pub async fn serve_until_shutdown(self) -> Result<(), ServerError> {
        let cfg = self.config.load();
        let udp_addr: SocketAddr = format!("{}:{}", cfg.control.bind_addr, cfg.port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], cfg.port)));
        let http_addr: SocketAddr = format!("{}:{}", cfg.control.bind_addr, cfg.web_port)
            .parse()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], cfg.web_port)));

        let udp = Arc::new(UdpTransport::bind(udp_addr, 1024 * 1024, 1024 * 1024)?);
        let listener = tokio::net::TcpListener::bind(http_addr).await?;
        let app = signaling_router(self.signaling.clone());

        info!(
            udp = %udp.local_addr(),
            signaling = %listener.local_addr()?,
            tick_rate = cfg.tick_rate,
            "CYG Game Server listening"
        );

        let pump_handle = tokio::spawn(run_udp_pump(
            udp,
            self.bus.clone(),
            self.peers.clone(),
            "default".to_string(),
            self.supervisor.shutdown_flag(),
        ));

        let shutdown_flag = self.supervisor.shutdown_flag();
        let server_fut = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });

        server_fut.await?;
        self.shutdown();
        let _ = pump_handle.await;
        Ok(())
    }

    pub fn shutdown(&self) {
        self.supervisor.request_shutdown(Some(&self.bus));
        self.supervisor.join_all();
    }
}
