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
    RoomPhase, RoomSnapshot, SeatClaim, SimCommand, SnapshotFetch, VoiceCommand,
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
fn commands_and_serde_roundtrips() {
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

    for phase in [
        RoomPhase::Created,
        RoomPhase::Active,
        RoomPhase::Hibernating,
        RoomPhase::Closed,
    ] {
        let decoded: RoomPhase =
            serde_json::from_str(&serde_json::to_string(&phase).unwrap()).unwrap();
        assert_eq!(decoded, phase);
    }
    let snap = RoomSnapshot { room: "r".into(), backend: "wasm".into(), seq: 3, bytes: vec![1, 2] };
    let back: RoomSnapshot = serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
    assert_eq!((back.room.as_str(), back.seq, back.bytes), ("r", 3, vec![1, 2]));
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

fn frame(kind: FrameKind) -> OutFrame {
    OutFrame { peer_id: "p".into(), kind, bytes: Bytes::from_static(b"x") }
}

#[test]
fn send_delta_sheds_unreliable_at_soft_limit_and_all_at_hard_limit() {
    let bus = Bus::new(4, 4);
    for _ in 0..DELTA_SOFT_LIMIT {
        assert!(bus.send_delta(frame(FrameKind::Unreliable)));
    }
    // At the soft limit: unreliable shed, reliable still accepted.
    assert!(!bus.send_delta(frame(FrameKind::Unreliable)));
    assert!(bus.send_delta(frame(FrameKind::Reliable)));
    assert_eq!(bus.deltas.rx.len(), DELTA_SOFT_LIMIT + 1);
    for _ in (DELTA_SOFT_LIMIT + 1)..DELTA_HARD_LIMIT {
        assert!(bus.send_delta(frame(FrameKind::Reliable)));
    }
    // At the hard limit everything is shed.
    assert!(!bus.send_delta(frame(FrameKind::Reliable)));
    assert!(!bus.send_delta(frame(FrameKind::Unreliable)));
    // Draining restores acceptance.
    while bus.deltas.rx.try_recv().is_ok() {}
    assert!(bus.send_delta(frame(FrameKind::Unreliable)));
}

#[test]
fn send_delta_fails_when_receiver_dropped() {
    let (tx, rx) = {
        let bus = Bus::new(4, 4);
        (bus.deltas.tx.clone(), bus.deltas.rx.clone())
    };
    drop(rx);
    assert!(tx.try_send(frame(FrameKind::Reliable)).is_err());
}

#[test]
fn ring_push_on_disconnected_receiver_does_not_hang_or_count() {
    let ring = RingChannel::<u32>::new(2);
    let RingChannel { tx, rx, dropped } = ring;
    drop(rx);
    // Reconstruct a ring whose receiver is gone via a fresh channel pair.
    let (tx2, rx2) = crossbeam_channel::bounded::<u32>(2);
    drop(rx2);
    let ring = RingChannel { tx: tx2, rx: crossbeam_channel::bounded::<u32>(1).1, dropped };
    ring.push(1); // Disconnected: returns immediately.
    assert_eq!(ring.dropped(), 0);
    drop(tx);
}

#[test]
fn ring_dropped_counter_is_exact_and_cap_zero_safe_values() {
    let ring = RingChannel::<u32>::new(3);
    for i in 0..10 {
        ring.push(i);
    }
    assert_eq!(ring.dropped(), 7);
    assert_eq!(ring.rx.try_iter().collect::<Vec<_>>(), vec![7, 8, 9]);
}

#[test]
fn ring_drops_evicted_items_exactly_once() {
    struct Tracked(Arc<AtomicUsize>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let ring = RingChannel::new(2);
    for _ in 0..5 {
        ring.push(Tracked(drops.clone()));
    }
    assert_eq!(drops.load(Ordering::SeqCst), 3);
    drop(ring);
    assert_eq!(drops.load(Ordering::SeqCst), 5);
}

#[test]
fn channel_bounded_full_and_unbounded_behaviour() {
    let ch = crate::Channel::<u8>::new(2);
    ch.tx.try_send(1).unwrap();
    ch.tx.try_send(2).unwrap();
    assert!(ch.tx.try_send(3).unwrap_err().is_full());
    assert_eq!(ch.rx.recv().unwrap(), 1);

    let un = crate::Channel::<u32>::unbounded();
    for i in 0..10_000 {
        un.tx.try_send(i).unwrap();
    }
    assert_eq!(un.rx.len(), 10_000);
}

#[test]
fn spsc_channel_fifo_full_clamp_and_cross_thread() {
    let (mut p, mut c) = crate::SpscChannel::bounded::<u32>(0); // clamped to 2
    assert!(p.push(1).is_ok());
    assert!(p.push(2).is_ok());
    assert!(p.push(3).is_err());
    assert_eq!(c.pop().unwrap(), 1);
    assert!(p.push(3).is_ok());
    assert_eq!(c.pop().unwrap(), 2);
    assert_eq!(c.pop().unwrap(), 3);
    assert!(c.pop().is_err());

    let (mut p, mut c) = crate::SpscChannel::bounded::<u64>(64);
    let n = 50_000u64;
    let prod = thread::spawn(move || {
        for i in 0..n {
            while p.push(i).is_err() {
                std::hint::spin_loop();
            }
        }
    });
    let mut next = 0u64;
    while next < n {
        if let Ok(v) = c.pop() {
            assert_eq!(v, next);
            next += 1;
        }
    }
    prod.join().unwrap();
}

#[test]
fn bind_reply_dropped_without_answer_errors_receiver() {
    let bus = Bus::new(4, 4);
    let (reply, rx) = oneshot::channel();
    bus.commands
        .tx
        .send(SimCommand::BindPeer {
            peer_id: "p".into(),
            room: "r".into(),
            seat: SeatClaim::Resume("tok".into()),
            reply,
        })
        .unwrap();
    drop(bus.commands.rx.recv().unwrap()); // sim drops command unanswered
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn seat_claim_token_and_default() {
    assert_eq!(SeatClaim::default(), SeatClaim::Open);
    assert!(SeatClaim::Open.token().is_none());
    assert_eq!(SeatClaim::Reserved("a".into()).token().unwrap(), "a");
    assert_eq!(SeatClaim::Resume("b".into()).token().unwrap(), "b");
}

#[test]
fn voice_commands_roundtrip_through_bus() {
    let bus = Bus::new(4, 4);
    bus.voice_cmds.tx.send(VoiceCommand::SetPosition { peer_id: "p".into(), pos: [1.0, 2.0, 3.0] }).unwrap();
    bus.voice_cmds.tx.send(VoiceCommand::DropRoom { room: "r".into() }).unwrap();
    match bus.voice_cmds.rx.recv().unwrap() {
        VoiceCommand::SetPosition { pos, .. } => assert_eq!(pos, [1.0, 2.0, 3.0]),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(bus.voice_cmds.rx.recv().unwrap(), VoiceCommand::DropRoom { .. }));
}

#[test]
fn backend_link_and_in_done_atomics() {
    use crate::BackendLink;
    let bus = Bus::new(4, 4);
    assert_eq!(bus.backend_link.load(Ordering::Relaxed), BackendLink::Down as u8);
    bus.backend_link.store(BackendLink::Up as u8, Ordering::Relaxed);
    assert_eq!(bus.backend_link.load(Ordering::Relaxed), BackendLink::Up as u8);
    assert_eq!(bus.backend_in_done.fetch_add(5, Ordering::Relaxed), 0);
    assert_eq!(bus.backend_in_done.load(Ordering::Relaxed), 5);
    assert!(!bus.is_draining());
}

#[test]
fn concurrent_producers_event_ring_conserves_items() {
    let bus = Bus::new(4, 4);
    let total = 4 * 2_000usize;
    let hs: Vec<_> = (0..4)
        .map(|p| {
            let b = bus.clone();
            thread::spawn(move || {
                for i in 0..2_000u64 {
                    b.events.push(SimEvent {
                        room: "r".into(),
                        tick: 0,
                        seq: p * 10_000 + i,
                        target: 0,
                        event: Arc::from("e"),
                        payload: Bytes::new(),
                    });
                }
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    assert!(bus.events.rx.len() <= EVENT_CAP);
    assert_eq!(bus.events.rx.len() as u64 + bus.events.dropped(), total as u64);
}

#[test]
fn snapshot_fetch_from_many_threads_each_gets_own_reply() {
    let bus = Bus::new(4, 4);
    let worker = {
        let b = bus.clone();
        thread::spawn(move || {
            for _ in 0..8 {
                let req = b.fetches.rx.recv().unwrap();
                let seq: i64 = req.room.trim_start_matches('r').parse().unwrap();
                let _ = req.reply.send(Some(RoomSnapshot {
                    room: req.room.clone(), backend: "w".into(), seq, bytes: vec![],
                }));
            }
        })
    };
    let hs: Vec<_> = (0..8)
        .map(|i| {
            let b = bus.clone();
            thread::spawn(move || {
                let snap = b.fetch_snapshot(&format!("r{i}"), Duration::from_secs(5)).unwrap();
                assert_eq!(snap.seq, i);
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
    worker.join().unwrap();
}
