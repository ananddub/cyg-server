use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::bus::channel::RingChannel;
use crate::bus::global::*;
use crate::bus::init::Bus;
use crate::clock::{mono_ns, tick_period};
use crate::init::frames::{FrameKind, InputMsg, OutFrame, PeerId, SimEvent, Via};
use crate::init::msg::{
    MapReload, MatchFinished, ReloadKind, RoomOwnership, RoomPhase, RoomSnapshot, SeatUpdate,
    SettingsReload, SimCommand, SnapshotFetch, StatWrite, WasmReload,
};

fn mk_input(player_id: i64, seq: u16, via: Via) -> InputMsg {
    InputMsg {
        player_id,
        seq,
        payload: bytes::Bytes::from(vec![seq as u8; 20]),
        arrival_ns: mono_ns(),
        via,
        command: false,
    }
}

/// Generic drop-oldest verifier for any `RingChannel<T>`.
fn assert_ring_eviction<T>(
    ring: &RingChannel<T>,
    cap: usize,
    overflow: usize,
    check_dropped: bool,
    make: impl Fn(usize) -> T,
    seq_of: impl Fn(&T) -> usize,
) {
    for i in 0..cap {
        ring.push(make(i));
    }
    if check_dropped {
        assert_eq!(ring.dropped(), 0);
    }

    for i in cap..(cap + overflow) {
        ring.push(make(i));
    }
    if check_dropped {
        assert_eq!(ring.dropped(), overflow as u64);
    }

    for expected in overflow..(cap + overflow) {
        let item = ring.rx.try_recv().expect("ring should hold latest cap items");
        assert_eq!(seq_of(&item), expected);
    }
    assert!(ring.rx.try_recv().is_err(), "ring should be empty after drain");
}

#[test]
fn ring_channels_evict_oldest_and_track_drops() {
    let bus = Bus::new(4, 4);

    assert_ring_eviction(
        &bus.inputs,
        4,
        10,
        true,
        |i| mk_input(1, i as u16, Via::NativeUdp),
        |m| m.seq as usize,
    );

    assert_ring_eviction(
        &bus.events,
        EVENT_CAP,
        15,
        true,
        |i| SimEvent {
            room: format!("r_{i}").into(),
            tick: i as i64,
            seq: i as u64,
            target: 1,
            event: Arc::from("hit"),
            payload: Bytes::from_static(b"ok"),
        },
        |e| e.seq as usize,
    );

    assert_ring_eviction(
        &bus.matches,
        MATCH_CAP,
        7,
        true,
        |i| MatchFinished {
            room: format!("r_{i}").into(),
            game_id: "g1".into(),
            end_reason: "done".into(),
            start_at_unix: 10,
            ended_at_unix: 20,
            ticks: 100,
            peak_players: 4,
            snapshot_seq: i as i64,
            result: vec![1, 2],
        },
        |m| m.snapshot_seq as usize,
    );

    assert_ring_eviction(
        &bus.snapshots,
        SNAPSHOT_CAP,
        5,
        false,
        |i| RoomSnapshot {
            room: format!("r_{i}").into(),
            backend: "wasm".into(),
            seq: i as i64,
            bytes: vec![i as u8; 8],
        },
        |s| s.seq as usize,
    );

    assert_ring_eviction(
        &bus.ownership,
        OWNERSHIP_CAP,
        3,
        true,
        |i| RoomOwnership {
            room: format!("r_{i}").into(),
            node: "n1".into(),
            game: "shooter".into(),
            state: RoomPhase::Active,
            peer: 2,
            tick: i as i64,
            snapshot_seq: i as i64,
        },
        |o| o.tick as usize,
    );

    assert_ring_eviction(
        &bus.seats,
        SEAT_CAP,
        4,
        true,
        |i| SeatUpdate {
            room: "r1".into(),
            seat: i as i64,
            user_id: (i % 2 == 0).then(|| "u1".to_string()),
        },
        |s| s.seat as usize,
    );

    assert_ring_eviction(
        &bus.stats,
        STAT_CAP,
        6,
        true,
        |i| StatWrite {
            room: "r1".into(),
            write_id: format!("w_{i}"),
            tick: i as i64,
            seat: 0,
            stat: "kills".into(),
            delta: -1,
        },
        |st| st.tick as usize,
    );
}

#[test]
fn ring_capacity_one_edge_case() {
    let bus = Bus::new(1, 1);
    for seq in 1..=100u16 {
        bus.inputs.push(mk_input(7, seq, Via::Browser));
    }
    assert_eq!(bus.inputs.dropped(), 99);
    let last = bus.inputs.rx.try_recv().unwrap();
    assert_eq!(last.seq, 100);
    assert_eq!(last.via, Via::Browser);
    assert!(bus.inputs.rx.try_recv().is_err());
}

#[test]
fn smol_str_inline_and_zero_copy_across_threads() {
    let bus = Bus::new(4, 4);
    let bus_rx = bus.clone();

    // Short PeerId (<= 23 bytes) stays inline on stack with zero heap allocation
    let short_peer: PeerId = "peer_42".into();
    assert!(!short_peer.is_heap_allocated());

    let raw_bytes = Bytes::from(vec![42u8; 256]);
    let bytes_addr = raw_bytes.as_ptr() as usize;
    let event_name: Arc<str> = Arc::from("player_spawned");
    let event_addr = event_name.as_ptr() as usize;

    let handle = thread::spawn(move || {
        let frame = bus_rx.deltas.rx.recv().unwrap();
        assert_eq!(frame.peer_id, "peer_42");
        assert_eq!(frame.kind, FrameKind::Reliable);
        assert_eq!(frame.bytes.as_ptr() as usize, bytes_addr);

        let ev = bus_rx.events.rx.recv().unwrap();
        assert_eq!(ev.room, "arena_1");
        assert_eq!(ev.event.as_ptr() as usize, event_addr);
    });

    bus.deltas
        .tx
        .send(OutFrame {
            peer_id: short_peer,
            kind: FrameKind::Reliable,
            bytes: raw_bytes,
        })
        .unwrap();

    bus.events.push(SimEvent {
        room: "arena_1".into(),
        tick: 1,
        seq: 1,
        target: 0,
        event: event_name,
        payload: Bytes::new(),
    });

    handle.join().unwrap();
}

#[test]
fn oneshot_fetch_snapshot_success_drop_full_and_timeout() {
    let bus = Bus::new(4, 4);
    let bus_worker = bus.clone();

    let handle = thread::spawn(move || {
        // 1. Success reply
        let req1 = bus_worker.fetches.rx.recv().unwrap();
        assert_eq!(req1.room, "arena_1");
        req1.reply
            .send(Some(RoomSnapshot {
                room: "arena_1".into(),
                backend: "wasm".into(),
                seq: 77,
                bytes: vec![1, 2, 3],
            }))
            .unwrap();

        // 2. None reply
        let req2 = bus_worker.fetches.rx.recv().unwrap();
        req2.reply.send(None).unwrap();

        // 3. Dropped sender returns immediately
        let req3 = bus_worker.fetches.rx.recv().unwrap();
        drop(req3.reply);
    });

    assert_eq!(
        bus.fetch_snapshot("arena_1", Duration::from_millis(200)).unwrap().seq,
        77
    );
    assert!(bus.fetch_snapshot("missing", Duration::from_millis(200)).is_none());

    let start = Instant::now();
    assert!(bus.fetch_snapshot("dropped", Duration::from_secs(5)).is_none());
    assert!(start.elapsed() < Duration::from_millis(200));

    handle.join().unwrap();

    // 4. Timeout when no worker responds
    let wait = Duration::from_millis(25);
    let t0 = Instant::now();
    assert!(bus.fetch_snapshot("slow", wait).is_none());
    assert!(t0.elapsed() >= wait);

    // 5. Queue full fails immediately without waiting
    while bus.fetches.rx.try_recv().is_ok() {}
    for i in 0..FETCH_CAP {
        let (tx, _rx) = oneshot::channel();
        bus.fetches
            .tx
            .try_send(SnapshotFetch {
                room: format!("r_{i}").into(),
                reply: tx,
            })
            .unwrap();
    }
    let t1 = Instant::now();
    assert!(bus.fetch_snapshot("overflow", Duration::from_secs(5)).is_none());
    assert!(t1.elapsed() < Duration::from_millis(50));
}

#[test]
fn commands_reloads_and_serde_roundtrips() {
    let bus = Bus::new(4, 4);
    let (reply_tx, reply_rx) = oneshot::channel();

    bus.commands
        .tx
        .send(SimCommand::BindPeer {
            peer_id: "peer_a".into(),
            room: "lobby".into(),
            seat: Default::default(),
            reply: reply_tx,
        })
        .unwrap();
    bus.commands
        .tx
        .send(SimCommand::Event {
            room: "lobby".into(),
            target: None,
            bytes: vec![9, 8, 7],
        })
        .unwrap();
    bus.commands
        .tx
        .send(SimCommand::DropPeer {
            peer_id: "peer_a".into(),
        })
        .unwrap();

    match bus.commands.rx.recv().unwrap() {
        SimCommand::BindPeer { peer_id, room, reply, .. } => {
            assert_eq!(peer_id, "peer_a");
            assert_eq!(room, "lobby");
            reply.send(crate::BindResult::Bound(123)).unwrap();
        }
        _ => panic!("expected BindPeer"),
    }
    assert_eq!(reply_rx.recv().unwrap(), crate::BindResult::Bound(123));

    assert!(matches!(bus.commands.rx.recv().unwrap(), SimCommand::Event { .. }));
    assert!(matches!(bus.commands.rx.recv().unwrap(), SimCommand::DropPeer { .. }));

    bus.reloads
        .tx
        .send(WasmReload {
            game_id: "g1".into(),
            game_key: "key".into(),
            version: 2,
            sha256: "abc".into(),
            bytes: vec![0, 97, 115, 109],
            kind: ReloadKind::Upload,
        })
        .unwrap();
    assert_eq!(bus.reloads.rx.recv().unwrap().kind, ReloadKind::Upload);

    bus.map_reloads
        .tx
        .send(MapReload {
            game_key: "key".into(),
            version: 3,
            format: "glb".into(),
            name: "arena".into(),
            bytes: vec![1, 2],
        })
        .unwrap();
    assert_eq!(bus.map_reloads.rx.recv().unwrap().name, "arena");

    bus.settings.tx.send(SettingsReload { tick_rate: 128 }).unwrap();
    assert_eq!(bus.settings.rx.recv().unwrap().tick_rate, 128);

    // Serde roundtrip for RoomOwnership (with SmolStr + RoomPhase)
    for phase in [
        RoomPhase::Created,
        RoomPhase::Active,
        RoomPhase::Hibernating,
        RoomPhase::Closed,
    ] {
        let row = RoomOwnership {
            room: "room_1".into(),
            node: "n1".into(),
            game: "shooter".into(),
            state: phase,
            peer: 4,
            tick: 10,
            snapshot_seq: 10,
        };
        let decoded: RoomOwnership = serde_json::from_str(&serde_json::to_string(&row).unwrap()).unwrap();
        assert_eq!(decoded.state, phase);
        assert_eq!(decoded.room, "room_1");
    }
}

#[test]
fn quanta_clock_monotonic_and_tick_period() {
    let mut prev = mono_ns();
    for _ in 0..10_000 {
        let now = mono_ns();
        assert!(now >= prev, "Clock went backwards: {now} < {prev}");
        prev = now;
    }

    let t0 = mono_ns();
    thread::sleep(Duration::from_millis(15));
    assert!(mono_ns().saturating_sub(t0) >= 10_000_000);

    assert_eq!(tick_period(128.0), Duration::from_nanos(7_812_500));
    assert_eq!(tick_period(60.0), Duration::from_nanos(16_666_666));
    assert_eq!(tick_period(0.0), Duration::from_secs(1));
    assert_eq!(tick_period(-50.0), Duration::from_secs(1));
    assert_eq!(tick_period(f64::NAN), Duration::from_secs(1));
}

#[test]
fn concurrent_mpmc_conservation_and_drain() {
    let bus = Bus::new(32, 32);
    let producers = 4usize;
    let per_producer = 1_500usize;
    let received = Arc::new(AtomicUsize::new(0));

    let consumers: Vec<_> = (0..2)
        .map(|_| {
            let b = bus.clone();
            let rec = received.clone();
            thread::spawn(move || {
                while !b.is_draining() || !b.inputs.rx.is_empty() {
                    if b.inputs.rx.recv_timeout(Duration::from_millis(5)).is_ok() {
                        rec.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        })
        .collect();

    let prod_handles: Vec<_> = (0..producers)
        .map(|p| {
            let b = bus.clone();
            thread::spawn(move || {
                for seq in 0..per_producer {
                    b.inputs.push(mk_input(p as i64, seq as u16, Via::NativeUdp));
                }
            })
        })
        .collect();

    for h in prod_handles {
        h.join().unwrap();
    }
    bus.request_drain();
    assert!(bus.is_draining());
    for h in consumers {
        h.join().unwrap();
    }

    let total = received.load(Ordering::Relaxed)
        + bus.inputs.dropped() as usize
        + bus.inputs.rx.len();
    assert_eq!(total, producers * per_producer);
}

#[test]
fn quanta_transit_latency_benchmark() {
    let bus = Bus::new(4096, 4096);
    let bus_rx = bus.clone();
    // `count` MUST stay <= the input ring capacity (4096): `RingChannel::push` never blocks —
    // it evicts the oldest entry on overflow. If the producer outruns the consumer by more
    // than the capacity, the consumer's blocking `recv()` blocks forever waiting for messages
    // that were evicted (a deficit deadlock — this hung the whole suite under valgrind, where
    // scheduling is far slower and less fair than native).
    let count = 4_096usize;

    let consumer = thread::spawn(move || {
        let mut latencies_ns = Vec::with_capacity(count);
        for _ in 0..count {
            let msg = bus_rx.inputs.rx.recv().unwrap();
            latencies_ns.push(mono_ns().saturating_sub(msg.arrival_ns));
        }
        latencies_ns
    });

    let start = Instant::now();
    for i in 0..count {
        bus.inputs.push(mk_input(1, i as u16, Via::NativeUdp));
    }
    let mut latencies = consumer.join().unwrap();
    latencies.sort_unstable();

    let p50 = latencies[count / 2];
    let p99 = latencies[(count * 99) / 100];
    eprintln!(
        "[Quanta Bus Latency] count={count} total={:?} | min={}ns p50={}ns p99={}ns max={}ns",
        start.elapsed(),
        latencies[0],
        p50,
        p99,
        latencies[count - 1]
    );

    assert_eq!(bus.inputs.dropped(), 0);
    assert!(p99 < 50_000_000);
}
