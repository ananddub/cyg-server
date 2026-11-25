//! `GameHost` server orchestrator wiring pinned `mio` UDP, pinned `sim` loop, and `axum` signaling.

use std::net::SocketAddr;
use std::sync::Arc;

use engine_bus::{Bus, PeerId, SimCommand, Via};
use engine_config::{GameConfig, SharedConfig, audit_secrets, shared_config};
use engine_manager::{RoomRegistry, ThreadState, ThreadSupervisor, TickTelemetry};
use engine_net::{MioUdpTransport, WsPeer};
use engine_signaling::{SignalHub, SignalMsg, signaling_router};
use engine_wasm::WasmRuntime;
use tracing::{debug, info};

use crate::error::ServerError;
use crate::matchmake::{MatchmakeState, matchmake_router};
use crate::net::{
    WebRtcControl, WsPeers, push_decoded_input, run_mio_udp_pump_with_bridges,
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

        let mut sig_rx = self.signaling.attach_server_sink();
        let sig_hub = self.signaling.clone();
        let sig_webrtc_tx = webrtc_tx.clone();
        tokio::spawn(async move {
            while let Some(msg) = sig_rx.recv().await {
                match msg {
                    SignalMsg::Offer { from, sdp, .. } => {
                        let (reply_tx, reply_rx) = oneshot::channel();
                        if sig_webrtc_tx
                            .send(WebRtcControl::Offer {
                                peer_id: from.clone(),
                                sdp,
                                reply: reply_tx,
                            })
                            .is_ok()
                            && let Ok(Ok(answer_sdp)) = reply_rx.await
                        {
                            debug!(peer = %from, "WebRTC SDP offer accepted, sending answer");
                            let _ = sig_hub
                                .send_to(
                                    from.as_str(),
                                    SignalMsg::Answer {
                                        from: "server".into(),
                                        to: from.clone(),
                                        sdp: answer_sdp,
                                    },
                                )
                                .await;
                        }
                    }
                    SignalMsg::Ice {
                        from, candidate, ..
                    } => {
                        let _ = sig_webrtc_tx.send(WebRtcControl::Ice {
                            peer_id: from,
                            candidate,
                        });
                    }
                    _ => {}
                }
            }
        });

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
        let ws_bus = self.bus.clone();
        let ws_peers_accept = ws_peers.clone();
        let ws_seq = Arc::new(std::sync::atomic::AtomicU64::new(1));
        tokio::spawn(async move {
            while let Ok((stream, remote)) = ws_listener.accept().await {
                let bus = ws_bus.clone();
                let peers = ws_peers_accept.clone();
                let conn_id = ws_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::spawn(async move {
                    let Ok(mut ws) = WsPeer::accept(stream).await else {
                        return;
                    };
                    let peer_id = PeerId::from(format!("ws_{conn_id}"));
                    let (reply_tx, reply_rx) = oneshot::channel();
                    if bus
                        .commands
                        .tx
                        .try_send(SimCommand::BindPeer {
                            peer_id: peer_id.clone(),
                            room: "default".into(),
                            reply: reply_tx,
                        })
                        .is_err()
                    {
                        return;
                    }
                    let Ok(pid) = reply_rx.await else {
                        return;
                    };
                    let (tx, mut rx) = tokio::sync::mpsc::channel(128);
                    let _ = peers.upsert_async(peer_id.clone(), tx).await;
                    info!(%peer_id, %remote, pid, "WebSocket game client connected");
                    loop {
                        tokio::select! {
                            outbound = rx.recv() => {
                                let Some(bytes) = outbound else { break; };
                                if ws.send_binary(bytes).await.is_err() {
                                    break;
                                }
                            }
                            inbound = ws.recv_binary() => {
                                match inbound {
                                    Some(Ok(bytes)) => push_decoded_input(&bus, pid, Via::Browser, &bytes),
                                    _ => break,
                                }
                            }
                        }
                    }
                    info!(%peer_id, pid, "WebSocket game client disconnected");
                    let _ = peers.remove_async(&peer_id).await;
                    let _ = bus.commands.tx.try_send(SimCommand::DropPeer { peer_id });
                });
            }
        });

        let net_bus = self.bus.clone();
        self.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
            run_mio_udp_pump_with_bridges(
                udp,
                net_bus,
                "default".to_string(),
                shutdown,
                Some(webrtc_rx),
                Some(ws_peers),
            );
        });
        self.supervisor.mark_thread("cyg-net-mio", ThreadState::Running);

        let listener = tokio::net::TcpListener::bind(http_addr).await?;
        let mm_state = MatchmakeState::new(self.rooms.clone(), cfg.max_clients, bound_ws.port());
        let app = signaling_router(self.signaling.clone()).merge(matchmake_router(mm_state));

        info!(
            udp = %bound_udp,
            ws_game = %bound_ws,
            signaling = %listener.local_addr()?,
            tick_rate = cfg.tick_rate,
            "CYG Game Server listening (pinned mio UDP + pinned sim + WebRTC/QUIC/WS)"
        );

        let shutdown_flag = self.supervisor.shutdown_flag();
        let server_fut = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        });

        server_fut.await?;
        self.shutdown();
        Ok(())
    }

    pub fn shutdown(&self) {
        self.supervisor.request_shutdown(Some(&self.bus));
        self.supervisor.join_all();
    }
}
