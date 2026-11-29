//! Benchmarks for `engine-signaling`: `SignalHub` peer/room bookkeeping (all in-memory —
//! scc maps + tokio mpsc, no sockets) and router construction.
//!
//! Benched: SignalHub::new, attach_server_sink, set_limits, require_credentials, admits,
//! address_of, register, register_from (with address accounting), unregister, send_to,
//! broadcast_room, may_signal, peer_count, room_peers, signaling_router.
//!
//! SKIPPED (with reason):
//! - `TlsListener`: needs a bound TcpListener + rustls `ServerConfig` (certs) + real TLS
//!   handshakes — network-bound.
//! - WebSocket handlers inside `signaling_router`: need live WS connections; only Router
//!   construction is benched.
//!
//! NOTE: `set_limits` / `require_credentials` / `attach_server_sink` are OnceLock one-shot
//! setters — they are benched against a fresh hub per iteration.

use std::net::IpAddr;
use std::sync::Arc;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_config::LimitsConfig;
use engine_signaling::{Authorizer, PeerId, RoomId, SignalHub, SignalMsg, signaling_router};

fn bench_signaling(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_signaling");
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

    g.bench_function("hub_new", |b| {
        b.iter(|| black_box(SignalHub::new()));
    });
    g.bench_function("attach_server_sink_fresh_hub", |b| {
        b.iter_batched(
            || SignalHub::new(),
            |hub| black_box(hub.attach_server_sink()),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("set_limits_fresh_hub", |b| {
        b.iter_batched(
            || SignalHub::new(),
            |hub| black_box(hub.set_limits(LimitsConfig::default())),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("require_credentials_fresh_hub", |b| {
        let auth: Authorizer = Arc::new(|_room, token| token.is_some());
        b.iter_batched(
            || SignalHub::new(),
            |hub| black_box(hub.require_credentials(auth.clone())),
            BatchSize::SmallInput,
        );
    });
    g.bench_function("admits_no_credentials", |b| {
        let hub = SignalHub::new();
        b.iter(|| black_box(hub.admits(black_box("room_1"), black_box(None))));
    });
    g.bench_function("peer_count_empty", |b| {
        let hub = SignalHub::new();
        b.iter(|| black_box(hub.peer_count()));
    });

    // Hub with 16 registered peers in one room — the steady-state fixture.
    let hub = Arc::new(SignalHub::new());
    let mut receivers = Vec::new();
    rt.block_on(async {
        for i in 0..16u32 {
            let peer: PeerId = format!("peer_{i}").into();
            let room: RoomId = "room_1".into();
            receivers.push(hub.register(peer, room, 16).await.unwrap());
        }
    });
    g.bench_function("register_16th_peer", |b| {
        let hub = hub.clone();
        b.iter_batched(
            || SignalHub::new(),
            |hub| {
                rt.block_on(async {
                    let peer: PeerId = "peer_x".into();
                    let room: RoomId = "room_1".into();
                    black_box(hub.register(peer, room, 16).await.is_ok());
                });
            },
            BatchSize::SmallInput,
        );
    });
    g.bench_function("register_from_with_address", |b| {
        b.iter_batched(
            || SignalHub::new(),
            |hub| {
                rt.block_on(async {
                    let peer: PeerId = "peer_x".into();
                    let room: RoomId = "room_1".into();
                    let addr = Some(IpAddr::from([203, 0, 113, 9]));
                    black_box(hub.register_from(peer, room, 16, addr).await.is_ok());
                });
            },
            BatchSize::SmallInput,
        );
    });
    g.bench_function("unregister_peer", |b| {
        // Re-register before every unregister so the removal path always has work.
        b.iter(|| {
            rt.block_on(async {
                let peer: PeerId = "peer_tmp".into();
                let room: RoomId = "room_1".into();
                let _ = hub.register(peer.clone(), room.clone(), 16).await;
                hub.unregister("peer_tmp", "room_1").await;
            });
        });
    });
    g.bench_function("send_to_one_peer", |b| {
        let mut receivers = &mut receivers;
        b.iter(|| {
            rt.block_on(async {
                let msg = SignalMsg::Join {
                    room: "room_1".into(),
                    peer_id: "peer_0".into(),
                };
                black_box(hub.send_to("peer_0", msg).await.is_ok());
                // Drain so the 16-slot buffer never fills and the send stays steady-state.
                let _ = receivers[0].try_recv();
            });
        });
    });
    g.bench_function("broadcast_room_16_peers", |b| {
        b.iter(|| {
            rt.block_on(async {
                let msg = SignalMsg::Offer {
                    from: "server".into(),
                    to: "peer_0".into(),
                    sdp: "v=0".into(),
                };
                hub.broadcast_room("room_1", black_box(Some("server")), &msg)
                    .await;
                // Drain every receiver so buffers stay clear for the next iteration.
                for rx in receivers.iter_mut() {
                    let mut drained = 0;
                    while rx.try_recv().is_ok() && drained < 64 {
                        drained += 1;
                    }
                }
            });
        });
    });
    g.bench_function("may_signal_same_room", |b| {
        b.iter(|| {
            rt.block_on(async {
                black_box(hub.may_signal("room_1", "peer_1").await);
            });
        });
    });
    g.bench_function("room_peers_16", |b| {
        b.iter(|| {
            rt.block_on(async {
                black_box(hub.room_peers("room_1").await);
            });
        });
    });
    g.bench_function("address_of_registered", |b| {
        b.iter(|| {
            rt.block_on(async {
                black_box(hub.address_of("peer_0").await);
            });
        });
    });
    g.bench_function("signaling_router_build", |b| {
        b.iter(|| black_box(signaling_router(hub.clone())));
    });

    // Keep receivers alive for the duration of the bench.
    black_box(&receivers);
    g.finish();
}

criterion_group!(benches, bench_signaling);
criterion_main!(benches);
