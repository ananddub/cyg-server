use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_manager::{RoomRegistry, TickTelemetry};

fn bench_manager(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_manager");

    let reg = RoomRegistry::new(1024);
    reg.create_room("bench", "pvp", 100_000, false, 0).unwrap();

    // 1. Seat ticket reserve + consume (splitmix64 token + scc::HashMap)
    g.bench_function("reserve_consume_seat", |b| {
        b.iter(|| {
            let t = reg.reserve_seat_ticket("bench", 100, 60_000).unwrap();
            black_box(reg.consume_seat_ticket(&t.token, 101).unwrap());
        });
    });

    // 2. Peer join + leave
    g.bench_function("join_and_leave_peer", |b| {
        b.iter(|| {
            reg.join_peer("bench", 100).unwrap();
            reg.leave_peer("bench", 101);
        });
    });

    // 3. List 100 rooms
    let list_reg = RoomRegistry::new(256);
    for i in 0..100 {
        list_reg
            .create_room(format!("r{i}").as_str(), "duo", 4, false, 0)
            .unwrap();
    }
    g.bench_function("list_rooms_100", |b| {
        b.iter(|| black_box(list_reg.list_rooms()));
    });

    // 4. Reap expired seats (empty scan)
    g.bench_function("reap_expired_seats", |b| {
        b.iter(|| black_box(reg.reap_expired_seats(999_999)));
    });

    // 5. HdrHistogram telemetry record
    let tel = TickTelemetry::new();
    g.bench_function("telemetry_record_us", |b| {
        b.iter(|| tel.record_us(black_box(450)));
    });

    g.finish();
}

criterion_group!(benches, bench_manager);
criterion_main!(benches);
