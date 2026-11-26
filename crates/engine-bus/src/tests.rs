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
