use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_config::GameConfig;
use engine_wasm::{WasmRoom, WasmRuntime};

fn bench_wasm(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_wasm");
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    let wat = r#"
        (module
            (memory (export "memory") 1)
            (func (export "alloc") (param i32) (result i32)
                (i32.const 1024)
            )
            (func (export "on_create"))
            (func (export "on_join") (param i32))
            (func (export "on_tick") (param i32 f32))
            (func (export "on_input") (param i32 i32 i32))
            (func (export "__collect"))
        )
    "#;
    rt.compile_and_cache("bench", wat.as_bytes()).unwrap();
    let pre = rt.get_pre_instance("bench").unwrap();
    let mut room = WasmRoom::instantiate_pre(&rt, &pre, "bench-room", 1, 4).unwrap();

    // 1. InstancePre room spawn
    g.bench_function("instantiate_pre_room", |b| {
        b.iter(|| black_box(WasmRoom::instantiate_pre(&rt, &pre, "r", 1, 4).unwrap()));
    });

    // 2. on_create / on_join / on_tick / on_input
    g.bench_function("on_create", |b| {
        b.iter(|| room.call_on_create().unwrap());
    });
    g.bench_function("on_join", |b| {
        b.iter(|| room.call_on_join(black_box(1)).unwrap());
    });
    g.bench_function("on_tick_noop", |b| {
        b.iter(|| room.call_on_tick(black_box(1), black_box(0.05)).unwrap());
    });
    g.bench_function("on_input_20b", |b| {
        b.iter(|| room.call_on_input(1, black_box(&[1u8; 20])).unwrap());
    });

    // 3. Guest GC __collect() call
    g.bench_function("collect_garbage", |b| {
        b.iter(|| room.collect_garbage().unwrap());
    });

    // 4. Full 64KB linear memory LZ4 snapshot
    g.bench_function("snapshot_memory_64kb_lz4", |b| {
        b.iter(|| black_box(room.snapshot_memory()));
    });

    g.finish();
}

criterion_group!(benches, bench_wasm);
criterion_main!(benches);
