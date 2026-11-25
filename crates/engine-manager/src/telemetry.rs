//! Exact p50 / p99 / max tick latency tracking via `hdrhistogram`.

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
            hist: Mutex::new(hist),
        }
    }

    #[inline]
    pub fn record_us(&self, micros: u64) {
        let _ = self.hist.lock().record(micros.max(1));
    }

    pub fn summary(&self) -> TelemetrySummary {
        let h = self.hist.lock();
        TelemetrySummary {
            count: h.len(),
            p50_us: h.value_at_quantile(0.50),
            p99_us: h.value_at_quantile(0.99),
            max_us: h.max(),
        }
    }

    pub fn reset(&self) {
        self.hist.lock().reset();
    }
}
