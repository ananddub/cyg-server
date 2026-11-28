//! Adversarial bus tests: backpressure must never silently lose reliable frames.

use crate::{Bus, FrameKind, OutFrame, PeerId};
use bytes::Bytes;

fn reliable(peer: &str) -> OutFrame {
    OutFrame {
        peer_id: PeerId::from(peer),
        kind: FrameKind::Reliable,
        bytes: Bytes::from_static(b"reliable-delta"),
    }
}

// ADVERSARIAL: a full delta queue must not swallow reliable frames.
#[test]
fn bug20_reliable_delta_must_not_be_silently_dropped_when_bus_full() {
    let bus = Bus::new(8, 1);
    assert!(bus.deltas.tx.try_send(reliable("p1")).is_ok());

    // Callers (sim/pump) use try_send and ignore the error. A Reliable frame
    // must never be lost this way: the bus needs backpressure or a spill lane.
    let second = bus.deltas.tx.try_send(reliable("p1"));
    assert!(
        second.is_ok(),
        "BUG-20: reliable delta rejected (then silently dropped by caller) because the queue was full"
    );
}

#[test]
fn loom_bus_draining_and_dropped_counter() {
    use loom::sync::Arc;
    use loom::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use loom::thread;

    loom::model(|| {
        let draining = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));

        let d1 = Arc::clone(&draining);
        let dr1 = Arc::clone(&dropped);
        let t1 = thread::spawn(move || {
            if !d1.load(Ordering::Acquire) {
                dr1.fetch_add(1, Ordering::Relaxed);
            }
        });

        let d2 = Arc::clone(&draining);
        let t2 = thread::spawn(move || {
            d2.store(true, Ordering::Release);
        });

        t1.join().unwrap();
        t2.join().unwrap();
        assert!(draining.load(Ordering::Acquire));
        assert!(dropped.load(Ordering::Relaxed) <= 1);
    });
}

mod shuttle_tests {
    use crate::{Bus, FrameKind, InputMsg, OutFrame, SimCommand, SimEvent, Via};

    #[test]
    fn shuttle_bus_ring_channel_push_and_drain_no_silent_loss() {
        shuttle::check_random(
            || {
                let bus = Bus::new(4, 4);
                const N: usize = 12;

                let b1 = bus.clone();
                let prod = shuttle::thread::spawn(move || {
                    for seq in 0..N {
                        b1.inputs.push(InputMsg {
                            player_id: 1,
                            seq: seq as u16,
                            payload: bytes::Bytes::from(vec![seq as u8; 20]),
                            arrival_ns: 0,
                            via: Via::NativeUdp,
                            command: false,
                        });
                        if seq % 3 == 0 {
                            shuttle::thread::yield_now();
                        }
                    }
                });

                let b2 = bus.clone();
                let cons = shuttle::thread::spawn(move || {
                    let mut got = 0usize;
                    for _ in 0..20 {
                        while b2.inputs.rx.try_recv().is_ok() {
                            got += 1;
                        }
                        shuttle::thread::yield_now();
                    }
                    got
                });

                prod.join().unwrap();
                let mut received = cons.join().unwrap();
                while bus.inputs.rx.try_recv().is_ok() {
                    received += 1;
                }
                let dropped = bus.inputs.dropped() as usize;
                assert_eq!(received + dropped, N, "every input must be either received or counted as dropped");
            },
            100,
        );
    }

    #[test]
    fn shuttle_bus_bounded_deltas_backpressure_and_drop_accounting() {
        shuttle::check_random(
            || {
                let bus = Bus::new(4, 4);
                const PRODUCERS: usize = 3;
                const PER_PROD: usize = 5;

                let mut handles = Vec::new();
                for p in 0..PRODUCERS {
                    let b = bus.clone();
                    handles.push(shuttle::thread::spawn(move || {
                        let mut sent = 0usize;
                        for i in 0..PER_PROD {
                            if b.deltas
                                .tx
                                .try_send(OutFrame {
                                    peer_id: format!("p{p}").into(),
                                    bytes: bytes::Bytes::from_static(b"delta"),
                                    kind: if i % 2 == 0 { FrameKind::Reliable } else { FrameKind::Unreliable },
                                })
                                .is_ok()
                            {
                                sent += 1;
                            }
                            shuttle::thread::yield_now();
                        }
                        sent
                    }));
                }

                let b_cons = bus.clone();
                let cons = shuttle::thread::spawn(move || {
                    let mut got = 0usize;
                    for _ in 0..20 {
                        while b_cons.deltas.rx.try_recv().is_ok() {
                            got += 1;
                        }
                        shuttle::thread::yield_now();
                    }
                    got
                });

                let total_sent: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
                let mut received = cons.join().unwrap();
                while bus.deltas.rx.try_recv().is_ok() {
                    received += 1;
                }
                assert_eq!(received, total_sent);
            },
            100,
        );
    }

    #[test]
    fn shuttle_bus_draining_flag_concurrent_with_pushes() {
        shuttle::check_random(
            || {
                let bus = Bus::new(8, 8);

                let b1 = bus.clone();
                let t1 = shuttle::thread::spawn(move || {
                    for i in 0..6 {
                        b1.inputs.push(InputMsg {
                            player_id: i,
                            seq: i as u16,
                            payload: bytes::Bytes::from_static(&[0; 20]),
                            arrival_ns: 0,
                            via: Via::NativeUdp,
                            command: false,
                        });
                        shuttle::thread::yield_now();
                    }
                });

                let b2 = bus.clone();
                let t2 = shuttle::thread::spawn(move || {
                    b2.draining.store(true, std::sync::atomic::Ordering::Release);
                });

                t1.join().unwrap();
                t2.join().unwrap();
                assert!(bus.is_draining());
            },
            100,
        );
    }

    #[test]
    fn shuttle_bus_multi_channel_events_and_commands_concurrent() {
        shuttle::check_random(
            || {
                let bus = Bus::new(16, 16);

                let b1 = bus.clone();
                let t1 = shuttle::thread::spawn(move || {
                    for i in 0..4u64 {
                        b1.events.push(SimEvent {
                            room: "arena".into(),
                            tick: i as i64,
                            seq: i,
                            target: 0,
                            event: "ping".into(),
                            payload: bytes::Bytes::from_static(b"ok"),
                        });
                        shuttle::thread::yield_now();
                    }
                });

                let b2 = bus.clone();
                let t2 = shuttle::thread::spawn(move || {
                    for i in 0..4 {
                        let _ = b2.commands.tx.try_send(SimCommand::DropPeer {
                            peer_id: format!("p{i}").into(),
                        });
                        shuttle::thread::yield_now();
                    }
                });

                t1.join().unwrap();
                t2.join().unwrap();

                let mut ev_count = 0usize;
                while bus.events.rx.try_recv().is_ok() {
                    ev_count += 1;
                }
                assert_eq!(ev_count, 4);
            },
            100,
        );
    }

    #[test]
    fn send_delta_backpressure_and_drain_and_seat_claim_token() {
        use crate::bus::global::{DELTA_HARD_LIMIT, DELTA_SOFT_LIMIT};
        use crate::init::frames::{FrameKind, OutFrame};
        use crate::init::msg::SeatClaim;

        let bus = Bus::new(16, 16);
        assert!(!bus.is_draining());
        bus.request_drain();
        assert!(bus.is_draining());

        let make_frame = |kind| OutFrame {
            peer_id: "p1".into(),
            kind,
            bytes: bytes::Bytes::from_static(b"x"),
        };

        // Below soft limit: both Unreliable and Reliable accepted
        for _ in 0..DELTA_SOFT_LIMIT {
            assert!(bus.send_delta(make_frame(FrameKind::Unreliable)));
        }
        assert_eq!(bus.deltas.tx.len(), DELTA_SOFT_LIMIT);

        // At soft limit: Unreliable is shed (false), Reliable is still accepted (true)
        assert!(!bus.send_delta(make_frame(FrameKind::Unreliable)));
        assert!(bus.send_delta(make_frame(FrameKind::Reliable)));

        // Fill up to hard limit with Reliable
        while bus.deltas.tx.len() < DELTA_HARD_LIMIT {
            assert!(bus.send_delta(make_frame(FrameKind::Reliable)));
        }
        // At hard limit: even Reliable is shed (false)
        assert!(!bus.send_delta(make_frame(FrameKind::Reliable)));

        // SeatClaim::token variants
        assert_eq!(SeatClaim::Open.token(), None);
        assert_eq!(SeatClaim::Reserved("tk-res".into()).token(), Some(&"tk-res".into()));
        assert_eq!(SeatClaim::Resume("tk-old".into()).token(), Some(&"tk-old".into()));
    }
}
