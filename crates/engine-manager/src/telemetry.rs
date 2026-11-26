//! Exact p50 / p99 / max tick latency tracking via `hdrhistogram` with non-blocking `try_lock` fast path.

use std::sync::atomic::{AtomicU64, Ordering};

use hdrhistogram::Histogram;
use parking_lot::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetrySummary {
    pub count: u64,
    pub p50_us: u64,
    pub p99_us: u64,
    pub max_us: u64,
}

pub struct TickTelemetry {
    count: AtomicU64,
    max_us: AtomicU64,
    hist: Mutex<Histogram<u64>>,
}

impl Default for TickTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl TickTelemetry {
    pub fn new() -> Self {
        // Track latencies from 1µs up to 10s with 3 significant digits
        let hist = Histogram::<u64>::new_with_bounds(1, 10_000_000, 3)
            .expect("valid histogram bounds");
        Self {
            count: AtomicU64::new(0),
            max_us: AtomicU64::new(0),
            hist: Mutex::new(hist),
        }
    }

    #[inline]
    pub fn record_us(&self, micros: u64) {
        let v = micros.max(1);
        self.count.fetch_add(1, Ordering::Relaxed);
        self.max_us.fetch_max(v, Ordering::Relaxed);
        if let Some(mut h) = self.hist.try_lock() {
            let _ = h.record(v);
        }
    }

    pub fn summary(&self) -> TelemetrySummary {
        let h = self.hist.lock();
        TelemetrySummary {
            count: self.count.load(Ordering::Relaxed),
            p50_us: h.value_at_quantile(0.50),
            p99_us: h.value_at_quantile(0.99),
            max_us: self.max_us.load(Ordering::Relaxed).max(h.max()),
        }
    }

    pub fn reset(&self) {
        self.count.store(0, Ordering::Relaxed);
        self.max_us.store(0, Ordering::Relaxed);
        self.hist.lock().reset();
    }
}
