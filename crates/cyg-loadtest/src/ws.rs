use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use bytes::BytesMut;
use engine_webrtc_protocol::{Opcode, encode_frame};

use crate::cli::Args;
use crate::report::LoadtestReport;

pub fn run(args: Args) -> Result<()> {
    let ws_url = format!("ws://{}/ws", args.addr);
    println!(
        "cyg-loadtest [WS MODE]: url={} clients={} pps={} duration={}s",
        ws_url, args.clients, args.pps, args.duration
    );

    let connected = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(AtomicU64::new(0));
    let total_tx = Arc::new(AtomicU64::new(0));
    let total_rx = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let interval = if args.pps > 0 {
        Duration::from_nanos(1_000_000_000 / args.pps)
    } else {
        Duration::from_millis(50)
    };

    let workers = args.clients.min(32).max(1);
    let per_worker = (args.clients + workers - 1) / workers;
    let mut handles = Vec::with_capacity(workers);

    for w in 0..workers {
        let count = if (w + 1) * per_worker > args.clients {
            args.clients.saturating_sub(w * per_worker)
        } else {
            per_worker
        };
        if count == 0 {
            continue;
        }
        let ws_url = ws_url.clone();
        let connected = Arc::clone(&connected);
        let errors = Arc::clone(&errors);
        let total_tx = Arc::clone(&total_tx);
        let total_rx = Arc::clone(&total_rx);
        let stop = Arc::clone(&stop);

        handles.push(std::thread::spawn(move || {
            let mut conns = Vec::with_capacity(count);
            for _ in 0..count {
                match tungstenite::connect(&ws_url) {
                    Ok((mut ws, _)) => {
                        if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws.get_mut() {
                            let _ = s.set_nonblocking(true);
                        }
                        connected.fetch_add(1, Ordering::Relaxed);
                        conns.push(ws);
                    }
                    Err(_) => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }

            let mut scratch = BytesMut::with_capacity(128);
            let mut seq: u16 = 1;
            let mut next_tick = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                if Instant::now() >= next_tick {
                    let frame = encode_frame(Opcode::Input, 0, seq, seq as u32, &[1u8; 20], &mut scratch);
                    for ws in &mut conns {
                        if ws.send(tungstenite::Message::Binary(frame.clone())).is_ok() {
                            total_tx.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    seq = seq.wrapping_add(1);
                    next_tick += interval;
                }
                for ws in &mut conns {
                    while let Ok(msg) = ws.read() {
                        if msg.is_binary() || msg.is_text() {
                            total_rx.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            for mut ws in conns {
                let _ = ws.close(None);
            }
        }));
    }

    std::thread::sleep(Duration::from_secs(args.duration));
    stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.join();
    }

    let elapsed = start.elapsed().as_secs_f64();
    let tx = total_tx.load(Ordering::Relaxed);
    let rx = total_rx.load(Ordering::Relaxed);
    let conn = connected.load(Ordering::Relaxed);
    let errs = errors.load(Ordering::Relaxed);
    let rep = LoadtestReport {
        mode: "ws".to_string(),
        transport: "ws".to_string(),
        clients_requested: args.clients,
        clients_connected: conn,
        errors: errs,
        success_rate_pct: if args.clients > 0 {
            (conn as f64 / args.clients as f64) * 100.0
        } else {
            100.0
        },
        duration_secs: elapsed,
        tx_packets: tx,
        rx_packets: rx,
        tx_pps: tx as f64 / elapsed,
        rx_pps: rx as f64 / elapsed,
        tx_mb: (tx * 28) as f64 / (1024.0 * 1024.0),
        rx_mb: (rx * 28) as f64 / (1024.0 * 1024.0),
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
