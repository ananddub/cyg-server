use std::sync::atomic::{AtomicU64, Ordering};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use crossbeam_utils::CachePadded;
use rtrb::{Consumer, Producer, RingBuffer};

/// Standard bounded MPMC channel pair.
pub struct Channel<T> {
    pub tx: Sender<T>,
    pub rx: Receiver<T>,
}

impl<T> Channel<T> {
    pub fn new(cap: usize) -> Self {
        let (tx, rx) = bounded(cap);
        Self { tx, rx }
    }

    pub fn unbounded() -> Self {
        let (tx, rx) = unbounded();
        Self { tx, rx }
    }
}

/// Non-blocking ring-buffer channel: drops oldest item on overflow so producers never stall.
pub struct RingChannel<T> {
    pub tx: Sender<T>,
    pub rx: Receiver<T>,
    pub dropped: CachePadded<AtomicU64>,
}

impl<T> RingChannel<T> {
    pub fn new(cap: usize) -> Self {
        let (tx, rx) = bounded(cap);
        Self {
            tx,
            rx,
            dropped: Default::default(),
        }
    }

    #[inline]
    pub fn push(&self, mut item: T) {
        loop {
            match self.tx.try_send(item) {
                Ok(()) => return,
                Err(TrySendError::Full(rejected)) => {
                    item = rejected;
                    let _ = self.rx.try_recv();
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                }
                Err(TrySendError::Disconnected(_)) => return,
            }
        }
    }

    #[inline]
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Wait-free single-producer single-consumer ring channel (`rtrb`) for pinned 1-to-1 hot lanes.
pub struct SpscChannel;

impl SpscChannel {
    #[inline]
    pub fn bounded<T>(cap: usize) -> (Producer<T>, Consumer<T>) {
        RingBuffer::new(cap.max(2))
    }
}
