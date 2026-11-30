use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use cyg_client::ClientState;
use engine_config::GameConfig;
use engine_manager::RoomRegistry;
use engine_net::MioUdpTransport;
use engine_server::GameHost;
use engine_server::matchmake::{MatchmakeState, matchmake_router};
use engine_server::net::run_mio_udp_pump;

use crate::cli::Args;
use crate::report::LoadtestReport;
use crate::util::*;

pub fn run(args: Args) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    let mut _host_guard: Option<GameHost> = None;
    let (udp_addr, http_addr) = if args.self_hosted {
        let mut cfg = GameConfig::default();
        cfg.port = 0;
        cfg.web_port = 0;
        cfg.max_rooms = 64;
        let host = GameHost::boot(cfg)?;
        host.start_simulation(None);

        let udp = MioUdpTransport::bind(
            "127.0.0.1:0".parse()?,
            4 * 1024 * 1024,
            4 * 1024 * 1024,
            false,
        )?;
        let udp_local = udp.local_addr();
        let bus = host.bus.clone();
        host.supervisor
            .spawn_pinned("cyg-net-mio", 0, move |shutdown| {
                run_mio_udp_pump(udp, bus, "relay".to_string(), shutdown);
            });

        let rooms = Arc::new(RoomRegistry::new(64));
        let mm_state = MatchmakeState::new(rooms, args.clients.max(1024) as u32, udp_local.port());
        let app = matchmake_router(mm_state);
        let http_local = rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            addr
        });

        _host_guard = Some(host);
        (udp_local, http_local)
    } else {
        (args.addr, args.http_addr)
    };

    println!(
        "cyg-loadtest [BOT MODE]: http={} udp={} room={} bots={} pps={} duration={}s",
        http_addr, udp_addr, args.room, args.clients, args.pps, args.duration
    );

    let joined = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(AtomicU64::new(0));
    let total_tx = Arc::new(AtomicU64::new(0));
    let total_rx = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let interval = tick_interval(args.pps);

    let counts = worker_counts(args.clients);
    let mut handles = Vec::with_capacity(counts.len());
    for count in counts {
        let room = args.room.clone();
        let joined = Arc::clone(&joined);
        let errors = Arc::clone(&errors);
        let total_tx = Arc::clone(&total_tx);
        let total_rx = Arc::clone(&total_rx);
        let stop = Arc::clone(&stop);

        handles.push(std::thread::spawn(move || {
            let udp_str = udp_addr.to_string();
            let mut clients = Vec::with_capacity(count);
            for _ in 0..count {
                let Ok(mut stream) = std::net::TcpStream::connect(http_addr) else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let req = format!(
                    "POST /matchmake/joinOrCreate/{room} HTTP/1.1\r\nHost: {http_addr}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
                if stream.write_all(req.as_bytes()).is_err() {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let mut resp = String::new();
                let _ = stream.read_to_string(&mut resp);
                if !resp.contains("200 OK") {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                joined.fetch_add(1, Ordering::Relaxed);

                let mut client = ClientState::new();
                if client.connect_udp(&udp_str).is_ok() {
                    clients.push(client);
                } else {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
            }

            let mut tick: u32 = 1;
            let mut next_tick = Instant::now();

            while !stop.load(Ordering::Relaxed) {
                if Instant::now() >= next_tick {
                    for c in &mut clients {
                        if c.send_input_net(false, tick, &[1u8; 20]) {
                            total_tx.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    tick = tick.wrapping_add(1);
                    next_tick += interval;
                }
                for c in &mut clients {
                    let n = c.poll_net();
                    if n > 0 {
                        total_rx.fetch_add(n as u64, Ordering::Relaxed);
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            for mut c in clients {
                c.disconnect();
            }
        }));
    }

    std::thread::sleep(Duration::from_secs(args.duration));
    stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.join();
    }
    if let Some(host) = _host_guard {
        host.shutdown();
    }

    let elapsed = start.elapsed().as_secs_f64();
    let tx = total_tx.load(Ordering::Relaxed);
    let rx = total_rx.load(Ordering::Relaxed);
    let conn = joined.load(Ordering::Relaxed);
    let errs = errors.load(Ordering::Relaxed);
    let rep = LoadtestReport {
        mode: "bot".to_string(),
        transport: "http+udp".to_string(),
        clients_requested: args.clients,
        clients_connected: conn,
        errors: errs,
        success_rate_pct: success_rate_pct(conn, args.clients),
        duration_secs: elapsed,
        tx_packets: tx,
        rx_packets: rx,
        tx_pps: per_sec(tx, elapsed),
        rx_pps: per_sec(rx, elapsed),
        tx_mb: bytes_to_mb(tx * EST_FRAME_BYTES),
        rx_mb: bytes_to_mb(rx * EST_FRAME_BYTES),
        latency_p50_ms: None,
        latency_p95_ms: None,
        latency_p99_ms: None,
        latency_max_ms: None,
    };
    rep.print_table();
    if let Some(ref path) = args.json {
        rep.write_json(path)?;
    }
    Ok(())
}
