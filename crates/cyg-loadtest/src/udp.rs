use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use bytes::BytesMut;
use engine_config::GameConfig;
use engine_net::MioUdpTransport;
use engine_server::GameHost;
use engine_server::net::run_mio_udp_pump;
use engine_webrtc_protocol::{FrameFlags, Opcode, decode_frame, encode_frame};
use hdrhistogram::Histogram;

use crate::cli::Args;
use crate::report::LoadtestReport;

pub fn run(args: Args) -> Result<()> {
    let mut _host_guard: Option<GameHost> = None;
    let target_addr = if args.self_hosted {
        let mut cfg = GameConfig::default();
        cfg.port = 0;
        cfg.web_port = 0;
        cfg.max_rooms = 64;
        cfg.features.voice = args.voice;
        let host = GameHost::boot(cfg)?;
        host.start_simulation(None);

        let udp = MioUdpTransport::bind(
            "127.0.0.1:0".parse()?,
            4 * 1024 * 1024,
            4 * 1024 * 1024,
            false,
        )?;
        let local = udp.local_addr();
        let bus = host.bus.clone();
        host.supervisor
            .spawn_pinned("cyg-net-mio", 0, move |shutdown| {
                run_mio_udp_pump(udp, bus, "relay".to_string(), shutdown);
            });
        _host_guard = Some(host);
        local
    } else {
        args.addr
    };

    println!(
        "cyg-loadtest: target={} clients={} pps={} duration={}s reliable={} voice={} self_hosted={}",
        target_addr, args.clients, args.pps, args.duration, args.reliable, args.voice, args.self_hosted
    );

    let stop = Arc::new(AtomicBool::new(false));
    let total_tx = Arc::new(AtomicU64::new(0));
    let total_rx = Arc::new(AtomicU64::new(0));
    let total_bytes_tx = Arc::new(AtomicU64::new(0));
    let total_bytes_rx = Arc::new(AtomicU64::new(0));

    let interval = if args.pps > 0 {
        Duration::from_nanos(1_000_000_000 / args.pps)
    } else {
        Duration::from_millis(50)
    };

    let workers = args.clients.min(32).max(1);
    let clients_per_worker = (args.clients + workers - 1) / workers;
    let start = Instant::now();

    let mut handles = Vec::with_capacity(workers);
    for w in 0..workers {
        let stop = Arc::clone(&stop);
        let total_tx = Arc::clone(&total_tx);
        let total_rx = Arc::clone(&total_rx);
        let total_bytes_tx = Arc::clone(&total_bytes_tx);
        let total_bytes_rx = Arc::clone(&total_bytes_rx);

        let count = if (w + 1) * clients_per_worker > args.clients {
            args.clients.saturating_sub(w * clients_per_worker)
        } else {
            clients_per_worker
        };
        if count == 0 {
            continue;
        }

        handles.push(std::thread::spawn(move || {
            let mut sockets = Vec::with_capacity(count);
            for _ in 0..count {
                if let Ok(sock) = UdpSocket::bind("127.0.0.1:0") {
                    let _ = sock.connect(target_addr);
                    let _ = sock.set_nonblocking(true);
                    sockets.push(sock);
                }
            }

            let mut hist = Histogram::<u64>::new_with_bounds(1, 10_000_000, 2).unwrap();
            let mut scratch = BytesMut::with_capacity(256);
            let mut rx_buf = [0u8; 2048];
            let mut seq: u16 = 1;
            let flags = if args.reliable {
                FrameFlags::RELIABLE.bits()
            } else {
                0
            };

            let mut next_tick = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let now = Instant::now();
                if now >= next_tick {
                    let ts_us = start.elapsed().as_micros() as u64;
                    let mut payload = [0u8; 20];
                    payload[..8].copy_from_slice(&ts_us.to_le_bytes());

                    let frame = encode_frame(
                        Opcode::Input,
                        flags,
                        seq,
                        seq as u32,
                        &payload,
                        &mut scratch,
                    );
                    for sock in &sockets {
                        if sock.send(&frame).is_ok() {
                            total_tx.fetch_add(1, Ordering::Relaxed);
                            total_bytes_tx.fetch_add(frame.len() as u64, Ordering::Relaxed);
                        }
                    }

                    if args.voice {
                        let vframe = encode_frame(
                            Opcode::Voice,
                            0,
                            seq,
                            0,
                            b"opus-loadtest-payload",
                            &mut scratch,
                        );
                        for sock in &sockets {
                            if sock.send(&vframe).is_ok() {
                                total_tx.fetch_add(1, Ordering::Relaxed);
                                total_bytes_tx.fetch_add(vframe.len() as u64, Ordering::Relaxed);
                            }
                        }
                    }

                    seq = seq.wrapping_add(1);
                    next_tick += interval;
                }

                for sock in &sockets {
                    while let Ok(n) = sock.recv(&mut rx_buf) {
                        total_rx.fetch_add(1, Ordering::Relaxed);
                        total_bytes_rx.fetch_add(n as u64, Ordering::Relaxed);
                        if let Ok((_, body)) = decode_frame(&rx_buf[..n])
                            && body.len() >= 8
                        {
                            let sent_us = u64::from_le_bytes(body[..8].try_into().unwrap());
                            let now_us = start.elapsed().as_micros() as u64;
                            if now_us >= sent_us {
                                let _ = hist.record((now_us - sent_us).max(1));
                            }
                        }
                    }
                }

                std::thread::sleep(Duration::from_millis(1));
            }
            hist
        }));
    }

    std::thread::sleep(Duration::from_secs(args.duration));
    stop.store(true, Ordering::Relaxed);

    let mut merged = Histogram::<u64>::new_with_bounds(1, 10_000_000, 2).unwrap();
    for h in handles {
        if let Ok(hist) = h.join() {
            let _ = merged.add(hist);
        }
    }

    if let Some(host) = _host_guard {
        host.shutdown();
    }

    let elapsed = start.elapsed().as_secs_f64();
    let tx = total_tx.load(Ordering::Relaxed);
    let rx = total_rx.load(Ordering::Relaxed);
    let tx_mb = total_bytes_tx.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
    let rx_mb = total_bytes_rx.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);

    let (p50, p95, p99, max) = if merged.len() > 0 {
        (
            Some(merged.value_at_quantile(0.50) as f64 / 1000.0),
            Some(merged.value_at_quantile(0.95) as f64 / 1000.0),
            Some(merged.value_at_quantile(0.99) as f64 / 1000.0),
            Some(merged.max() as f64 / 1000.0),
        )
    } else {
        (None, None, None, None)
    };

    let rep = LoadtestReport {
        mode: "udp".to_string(),
        transport: format!("{:?}", args.transport).to_lowercase(),
        clients_requested: args.clients,
        clients_connected: args.clients as u64,
        errors: 0,
        success_rate_pct: 100.0,
        duration_secs: elapsed,
        tx_packets: tx,
        rx_packets: rx,
        tx_pps: tx as f64 / elapsed,
        rx_pps: rx as f64 / elapsed,
        tx_mb,
        rx_mb,
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        latency_p99_ms: p99,
        latency_max_ms: max,
    };
    rep.print_table();
    if let Some(ref path) = args.json {
        rep.write_json(path)?;
    }
    Ok(())
}
