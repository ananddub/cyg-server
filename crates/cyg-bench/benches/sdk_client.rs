use criterion::{Criterion, black_box, criterion_group, criterion_main};
use cyg_client::ClientState;
use cyg_client::ffi::{cyg_client_alloc, cyg_client_dealloc, cyg_client_feed_packet, cyg_client_free, cyg_client_new};

fn bench_sdk(c: &mut Criterion) {
    let mut g = c.benchmark_group("cyg_client");
    let mut client = ClientState::new();
    let payload = [42u8; 20];

    // 1. Encode player input frame
    g.bench_function("encode_input", |b| {
        b.iter(|| black_box(client.encode_input(false, 100, black_box(&payload))));
    });

    // 2. Encode 64B Opus voice frame
    let opus = [0xAAu8; 64];
    g.bench_function("encode_voice_64b", |b| {
        b.iter(|| black_box(client.encode_voice(black_box(&opus))));
    });

    // 3. Encode custom message
    g.bench_function("encode_message", |b| {
        b.iter(|| black_box(client.encode_message(black_box("chat"), black_box(b"hello world"))));
    });

    // 4. Feed incoming packet + pop event
    let msg_pkt = client.encode_message("chat", b"hello world");
    g.bench_function("feed_packet_and_pop", |b| {
        b.iter(|| {
            client.feed_packet(black_box(&msg_pkt));
            while client.pop_event().is_some() {}
        });
    });

    // 5. Entity lookup (get_f32)
    g.bench_function("get_f32_lookup", |b| {
        b.iter(|| black_box(client.get_f32(black_box(1), black_box("x"))));
    });

    // 6. FFI C-ABI alloc + dealloc (64B)
    g.bench_function("ffi_alloc_dealloc_64b", |b| {
        b.iter(|| unsafe {
            let p = cyg_client_alloc(64);
            cyg_client_dealloc(p, 64);
        });
    });

    // 7. FFI C-ABI feed_packet
    let ffi_c = cyg_client_new();
    g.bench_function("ffi_feed_packet", |b| {
        b.iter(|| unsafe {
            cyg_client_feed_packet(ffi_c, msg_pkt.as_ptr(), msg_pkt.len() as i32);
        });
    });
    unsafe { cyg_client_free(ffi_c) };

    g.finish();
}

criterion_group!(benches, bench_sdk);
criterion_main!(benches);
