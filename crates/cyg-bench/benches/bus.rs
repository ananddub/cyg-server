use std::thread;
use std::time::Duration;

use bytes::Bytes;
use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_bus::{
    Bus, FrameKind, InputMsg, OutFrame, PeerId, RingChannel, RoomSnapshot, SeatClaim, SpscChannel,
    Via, clock::mono_ns, clock::tick_period,
};

/// Same shape as the in-crate test helper: a 20-byte input stamped with the quanta clock.
fn mk_input(player_id: i64, seq: u16, via: Via) -> InputMsg {
    InputMsg {
        player_id,
        seq,
        payload: Bytes::from(vec![seq as u8; 20]),
        arrival_ns: mono_ns(),
        via,
        command: false,
    }
}

fn bench_bus(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_bus");
    let bus = Bus::new(1024, 1024);

    // 1. Hot-path Input RingChannel push + pop
    g.bench_function("input_ring_push_pop", |b| {
        b.iter(|| {
            bus.inputs.push(InputMsg {
                player_id: 1,
                seq: 1,
                payload: bytes::Bytes::from_static(&[0; 20]),
                arrival_ns: mono_ns(),
                via: Via::NativeUdp,
                command: false,
            });
            black_box(bus.inputs.rx.try_recv().ok());
        });
    });

    // 2. RingChannel overflow eviction (cap=1, always evicts oldest)
    let full_ring: RingChannel<u64> = RingChannel::new(1);
    full_ring.push(0);
    g.bench_function("ring_overflow_evict", |b| {
        b.iter(|| full_ring.push(black_box(42)));
    });

    // 3. Unbounded deltas channel (reliable + unreliable OutFrame)
    g.bench_function("delta_unbounded_send_recv", |b| {
        b.iter(|| {
            let _ = bus.deltas.tx.send(OutFrame {
                peer_id: PeerId::from("p1"),
                kind: FrameKind::Reliable,
                bytes: Bytes::from_static(b"reliable-delta-payload"),
            });
            black_box(bus.deltas.rx.try_recv().ok());
        });
    });

    // 4. Bounded command channel (try_send + try_recv)
    let cmd_chan: engine_bus::Channel<u64> = engine_bus::Channel::new(1024);
    g.bench_function("channel_bounded_send_recv", |b| {
        b.iter(|| {
            let _ = cmd_chan.tx.try_send(black_box(99));
            black_box(cmd_chan.rx.try_recv().ok());
        });
    });

    // 5. Monotonic quanta clock read
    g.bench_function("clock_mono_ns", |b| {
        b.iter(|| black_box(mono_ns()));
    });

    // 6. Cache-padded atomic draining check
    g.bench_function("is_draining_check", |b| {
        b.iter(|| black_box(bus.is_draining()));
    });

    // 7. Bus::new — 18 channel allocations (fixture cost, documented for awareness)
    g.bench_function("bus_new_full_alloc", |b| {
        b.iter(|| black_box(Bus::new(1024, 1024)));
    });

    // 8. send_delta steady state (send + drain keeps the backlog tiny)
    g.bench_function("send_delta_normal", |b| {
        b.iter(|| {
            let sent = bus.send_delta(OutFrame {
                peer_id: PeerId::from("p1"),
                kind: FrameKind::Reliable,
                bytes: Bytes::from_static(b"delta"),
            });
            black_box(sent);
            let _ = bus.deltas.rx.try_recv();
        });
    });

    // 9. send_delta shed path: backlog at/above DELTA_SOFT_LIMIT rejects unreliable frames
    g.bench_function("send_delta_shed_unreliable_soft_limit", |b| {
        b.iter_batched(
            || {
                let shed_bus = Bus::new(1024, 1024);
                let frame = OutFrame {
                    peer_id: PeerId::from("p1"),
                    kind: FrameKind::Reliable,
                    bytes: Bytes::from_static(b"backlog"),
                };
                while shed_bus.deltas.tx.len() < engine_constants::bus::DELTA_SOFT_LIMIT {
                    let _ = shed_bus.deltas.tx.send(frame.clone());
                }
                shed_bus
            },
            |shed_bus| {
                black_box(shed_bus.send_delta(OutFrame {
                    peer_id: PeerId::from("p1"),
                    kind: FrameKind::Unreliable,
                    bytes: Bytes::from_static(b"shed-me"),
                }));
            },
            BatchSize::SmallInput,
        );
    });

    // 10. request_drain (relaxed atomic store)
    g.bench_function("request_drain", |b| {
        b.iter(|| bus.request_drain());
    });

    // 11. fetch_snapshot success path (responder thread replies immediately).
    // The responder thread is detached: the bench process exits after the run, reaping it.
    {
        let responder_bus = Bus::new(64, 64);
        thread::spawn(move || loop {
            match responder_bus.fetches.rx.recv() {
                Ok(req) => {
                    let _ = req.reply.send(Some(RoomSnapshot {
                        room: req.room.clone(),
                        backend: "bench".into(),
                        seq: 1,
                        bytes: vec![0u8; 128],
                    }));
                }
                Err(_) => break,
            }
        });
        g.bench_function("fetch_snapshot_success", |b| {
            b.iter(|| {
                black_box(bus.fetch_snapshot("bench_room", Duration::from_secs(1)).is_some());
            });
        });

        // 12. fetch_snapshot timeout path (nobody home — waits the full duration)
        g.bench_function("fetch_snapshot_timeout_1ms", |b| {
            b.iter(|| {
                black_box(bus.fetch_snapshot("missing", Duration::from_millis(1)).is_none());
            });
        });
    }

    // 13. tick_period (1 division + clamp)
    g.bench_function("tick_period_128hz", |b| {
        b.iter(|| black_box(tick_period(128.0)));
    });

    // 14. SPSC ring (rtrb) push/pop pair
    {
        let (mut prod, mut cons) = SpscChannel::bounded::<u64>(1024);
        g.bench_function("spsc_push_pop_pair", |b| {
            b.iter(|| {
                let _ = prod.push(black_box(42u64));
                black_box(cons.pop().ok());
            });
        });
    }

    // 15. SeatClaim token extraction
    g.bench_function("seat_claim_token_reserved", |b| {
        let claim = SeatClaim::Reserved("seat-token-abc123".into());
        b.iter(|| black_box(claim.token()));
    });
    g.bench_function("seat_claim_token_open_none", |b| {
        b.iter(|| black_box(SeatClaim::Open.token()));
    });

    // 16. Ring round-trip transit: push 1024 stamped inputs, drain them and accumulate the
    // per-message transit delta. count (1024) is well below the ring cap (4096), so eviction
    // is impossible — this is the criterion analogue of the in-crate latency test, minus the
    // cross-thread scheduling noise (single-threaded round-trip through the ring).
    {
        const COUNT: usize = 1024;
        let lat_bus = Bus::new(4096, 4096);
        g.bench_function("bus_ring_roundtrip_1024", |b| {
            b.iter(|| {
                let mut max_transit_ns = 0u64;
                for i in 0..COUNT {
                    lat_bus.inputs.push(mk_input(1, i as u16, Via::NativeUdp));
                }
                while let Ok(msg) = lat_bus.inputs.rx.try_recv() {
                    let t = mono_ns().saturating_sub(msg.arrival_ns);
                    if t > max_transit_ns {
                        max_transit_ns = t;
                    }
                }
                black_box(max_transit_ns);
            });
        });
    }

    g.finish();
}

criterion_group!(benches, bench_bus);
criterion_main!(benches);
