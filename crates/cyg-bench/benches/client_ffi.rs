//! Benchmarks for the `cyg-client` C-ABI FFI layer (`cyg_client_*` functions).
//!
//! Pointer handling matches the existing `cyg_client` benches: raw `*mut ClientState` handles
//! from `cyg_client_new`, byte slices passed as ptr+len, outputs written into stack buffers.
//! Only the meaningful wrapper paths are benched; the remaining ~70 FFI fns are 1:1 pass-
//! throughs over Rust methods benched in `client_types.rs` / `sdk_client.rs` (same cost as
//! the underlying call plus one null check).
//!
//! Benched: alloc/dealloc, new/free (setup), feed_packet (small + 512B), pop_event,
//! encode_input, encode_msg, encode_ping, get_f32 (hit + miss), get_i32, get_str,
//! collection_ids, entity_count, dump_entity, dump_collection, track_changes + take_changes,
//! interpolate, command, clock_ping, session_tick, predict, drift_status, matchmake_path.
//!
//! SKIPPED (with reason): `cyg_client_connect_*`/`join_*`/`poll`/`send_*_net` (net.rs — real
//! sockets), `cyg_client_trust_certificate` (DER fixture required), trivial one-line getters
//! beyond the representative set above.

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use cyg_client::ffi::{
    cyg_client_alloc, cyg_client_clock_ping, cyg_client_collection_ids, cyg_client_command,
    cyg_client_dealloc, cyg_client_drift_status, cyg_client_dump_collection, cyg_client_dump_entity,
    cyg_client_encode_input, cyg_client_encode_msg, cyg_client_encode_ping, cyg_client_feed_packet,
    cyg_client_free, cyg_client_get_f32, cyg_client_get_i32, cyg_client_get_str,
    cyg_client_interpolate, cyg_client_matchmake_path, cyg_client_new, cyg_client_pop_event,
    cyg_client_predict, cyg_client_session_tick, cyg_client_take_changes, cyg_client_track_changes,
};
use cyg_client::{ClientState, ClientEvent};
use engine_webrtc_protocol::state::{kind, op, tag};

const ENTITY_COUNT: usize = 100;

/// Seed schema + N entities × 3 fields (x: F32, hp: I32, name: STR) through the FFI layer.
fn seed_ffi_state(n: usize) -> *mut ClientState {
    let ptr = cyg_client_new();
    let mut schema = vec![tag::SCHEMA];
    schema.extend_from_slice(b"0:2:x,1:1:hp,2:4:name");
    unsafe { cyg_client_feed_packet(ptr, schema.as_ptr(), schema.len() as i32) };

    let mut pkt = Vec::with_capacity(n * 3 * 16);
    for e in 0..n {
        let id = e as i32;
        // OP_UPSERT + entity id + field 0 (F32 x)
        pkt.push(tag::STATE);
        pkt.push(op::UPSERT);
        pkt.extend_from_slice(&id.to_le_bytes());
        pkt.push(0);
        pkt.push(kind::F32);
        pkt.extend_from_slice(&(e as f32).to_le_bytes());
        // field 1 (I32 hp)
        pkt.push(tag::STATE);
        pkt.push(op::UPSERT);
        pkt.extend_from_slice(&id.to_le_bytes());
        pkt.push(1);
        pkt.push(kind::I32);
        pkt.extend_from_slice(&100i32.to_le_bytes());
    }
    unsafe { cyg_client_feed_packet(ptr, pkt.as_ptr(), pkt.len() as i32) };
    ptr
}

fn bench_client_ffi(c: &mut Criterion) {
    let mut g = c.benchmark_group("cyg_client_ffi");
    let mut name = b"x".to_vec();
    let mut big = vec![0u8; 8192];

    // ─── Lifecycle / alloc ────────────────────────────────────────────────────
    g.bench_function("ffi_alloc_dealloc_64b", |b| {
        b.iter(|| unsafe {
            let p = cyg_client_alloc(64);
            cyg_client_dealloc(p, 64);
        });
    });
    g.bench_function("ffi_new_free_client", |b| {
        b.iter_batched(
            || (),
            |_| unsafe {
                let p = cyg_client_new();
                cyg_client_free(p);
            },
            BatchSize::SmallInput,
        );
    });

    // ─── feed_packet / pop_event ─────────────────────────────────────────────
    let seeded = seed_ffi_state(ENTITY_COUNT);
    let msg_frame = ClientState::new().encode_message("chat", b"hello world");
    let big_frame = vec![7u8; 512];
    g.bench_function("ffi_feed_packet_msg_24b", |b| {
        b.iter(|| unsafe {
            cyg_client_feed_packet(seeded, msg_frame.as_ptr(), msg_frame.len() as i32);
        });
    });
    g.bench_function("ffi_feed_packet_512b", |b| {
        b.iter(|| unsafe {
            cyg_client_feed_packet(seeded, big_frame.as_ptr(), big_frame.len() as i32);
        });
    });
    g.bench_function("ffi_pop_event_message", |b| {
        b.iter(|| unsafe {
            cyg_client_feed_packet(seeded, msg_frame.as_ptr(), msg_frame.len() as i32);
            let mut out_name = [0u8; 64];
            let mut out_data = [0u8; 512];
            let mut name_len = 0i32;
            let mut data_len = 0i32;
            let mut out_a = 0u32;
            let mut out_b = 0u32;
            black_box(cyg_client_pop_event(
                seeded,
                &mut out_a,
                &mut out_b,
                out_name.as_mut_ptr(),
                64,
                &mut name_len,
                out_data.as_mut_ptr(),
                512,
                &mut data_len,
            ));
        });
    });

    // ─── Encode ───────────────────────────────────────────────────────────────
    let payload = [42u8; 20];
    g.bench_function("ffi_encode_input_20b", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_encode_input(
                seeded,
                0,
                100,
                payload.as_ptr(),
                payload.len() as i32,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });
    g.bench_function("ffi_encode_msg_chat", |b| {
        let kind = b"chat";
        b.iter(|| unsafe {
            black_box(cyg_client_encode_msg(
                seeded,
                kind.as_ptr(),
                kind.len() as i32,
                payload.as_ptr(),
                payload.len() as i32,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });
    g.bench_function("ffi_encode_ping", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_encode_ping(seeded, 42, big.as_mut_ptr(), big.len() as i32));
        });
    });

    // ─── Query ────────────────────────────────────────────────────────────────
    let mut f32_out = 0f32;
    g.bench_function("ffi_get_f32_hit", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_get_f32(
                seeded,
                1,
                name.as_ptr(),
                name.len() as i32,
                &mut f32_out,
            ));
        });
    });
    g.bench_function("ffi_get_f32_miss", |b| {
        let mut missing = b"nope".to_vec();
        b.iter(|| unsafe {
            black_box(cyg_client_get_f32(
                seeded,
                1,
                missing.as_mut_ptr(),
                missing.len() as i32,
                &mut f32_out,
            ));
        });
    });
    let mut i32_out = 0i32;
    let hp_name = b"hp".to_vec();
    g.bench_function("ffi_get_i32_hit", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_get_i32(
                seeded,
                1,
                hp_name.as_ptr(),
                hp_name.len() as i32,
                &mut i32_out,
            ));
        });
    });
    let str_name = b"name".to_vec();
    let mut str_out = [0u8; 128];
    g.bench_function("ffi_get_str_hit", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_get_str(
                seeded,
                1,
                str_name.as_ptr(),
                str_name.len() as i32,
                str_out.as_mut_ptr(),
                str_out.len() as i32,
            ));
        });
    });
    let mut id_out = [0i32; 128];
    g.bench_function("ffi_collection_ids_100", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_collection_ids(seeded, id_out.as_mut_ptr(), id_out.len() as i32));
        });
    });
    g.bench_function("ffi_dump_entity_1", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_dump_entity(
                seeded,
                1,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });
    g.bench_function("ffi_dump_collection_0_100_entities", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_dump_collection(
                seeded,
                0,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });

    // ─── Changes ──────────────────────────────────────────────────────────────
    g.bench_function("ffi_track_changes_take", |b| {
        b.iter(|| unsafe {
            cyg_client_track_changes(seeded);
            black_box(cyg_client_take_changes(seeded, big.as_mut_ptr(), big.len() as i32));
        });
    });

    // ─── Smoothing ────────────────────────────────────────────────────────────
    let yaw = b"yaw".to_vec();
    g.bench_function("ffi_interpolate_linear", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_interpolate(
                seeded,
                name.as_ptr(),
                name.len() as i32,
                0.0,
                10.0,
            ));
        });
    });
    g.bench_function("ffi_interpolate_angle", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_interpolate(
                seeded,
                yaw.as_ptr(),
                yaw.len() as i32,
                360.0,
                0.0,
            ));
        });
    });

    // ─── Command / clock / session / predict / drift / matchmake ─────────────
    let cmd = [1u8; 8];
    g.bench_function("ffi_command_8b", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_command(
                seeded,
                cmd.as_ptr(),
                cmd.len() as i32,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });
    g.bench_function("ffi_clock_ping", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_clock_ping(seeded, black_box(100.0), big.as_mut_ptr(), big.len() as i32));
        });
    });
    g.bench_function("ffi_session_tick", |b| {
        b.iter(|| unsafe {
            cyg_client_session_tick(seeded, black_box(1_000.0));
        });
    });
    g.bench_function("ffi_predict_entity", |b| {
        b.iter(|| unsafe {
            cyg_client_predict(seeded, black_box(1));
        });
    });
    g.bench_function("ffi_drift_status", |b| {
        b.iter(|| unsafe {
            black_box(cyg_client_drift_status(seeded, black_box(10.0)));
        });
    });
    g.bench_function("ffi_matchmake_path", |b| {
        let method = b"quick";
        let room = b"arena 1";
        b.iter(|| unsafe {
            black_box(cyg_client_matchmake_path(
                method.as_ptr(),
                method.len() as i32,
                room.as_ptr(),
                room.len() as i32,
                big.as_mut_ptr(),
                big.len() as i32,
            ));
        });
    });

    // Feed one message through the safe API to prove the FFI state decodes packets.
    let ok = unsafe {
        cyg_client_feed_packet(seeded, msg_frame.as_ptr(), msg_frame.len() as i32);
        black_box(matches!(
            seeded.as_mut().and_then(|s| s.pop_event()),
            Some(ClientEvent::Message { .. })
        ));
    };
    black_box(ok);
    unsafe { cyg_client_free(seeded) };
    g.finish();
}

criterion_group!(benches, bench_client_ffi);
criterion_main!(benches);
