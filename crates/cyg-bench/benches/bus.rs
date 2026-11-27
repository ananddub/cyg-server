use bytes::Bytes;
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_bus::{
    Bus, FrameKind, InputMsg, OutFrame, PeerId, RingChannel, Via, clock::mono_ns,
};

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

    g.finish();
}

criterion_group!(benches, bench_bus);
criterion_main!(benches);
