//! Shared helpers for all loadtest modes: pacing, worker split, stats math.

use std::time::Duration;

use hdrhistogram::Histogram;

/// Max OS threads used to drive simulated clients.
pub const MAX_WORKERS: usize = 32;
/// Fallback tick interval when `pps == 0`.
pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(50);
/// Approximate wire size of one input frame (header + 20B payload), used when
/// the transport does not expose real byte counts.
pub const EST_FRAME_BYTES: u64 = 28;

/// Per-client send interval for `pps` packets/second (`pps == 0` -> 50ms).
pub fn tick_interval(pps: u64) -> Duration {
    if pps == 0 {
        DEFAULT_INTERVAL
    } else {
        Duration::from_nanos((1_000_000_000 / pps).max(1))
    }
}

/// Evenly split `clients` over at most [`MAX_WORKERS`] workers.
/// Returned counts are all non-zero and sum to `clients`.
pub fn worker_counts(clients: usize) -> Vec<usize> {
    let workers = clients.clamp(1, MAX_WORKERS);
    if clients == 0 {
        return Vec::new();
    }
    let base = clients / workers;
    let extra = clients % workers;
    (0..workers).map(|i| base + usize::from(i < extra)).collect()
}

pub fn success_rate_pct(connected: u64, requested: usize) -> f64 {
    if requested == 0 {
        100.0
    } else {
        connected as f64 / requested as f64 * 100.0
    }
}

pub fn per_sec(count: u64, secs: f64) -> f64 {
    if secs > 0.0 { count as f64 / secs } else { 0.0 }
}

pub fn bytes_to_mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

pub fn new_hist() -> Histogram<u64> {
    Histogram::<u64>::new_with_bounds(1, 10_000_000, 2).expect("static histogram bounds are valid")
}

/// (p50, p95, p99, max) in milliseconds from a microsecond histogram.
pub fn latency_ms(h: &Histogram<u64>) -> Option<(f64, f64, f64, f64)> {
    if h.is_empty() {
        return None;
    }
    let ms = |v: u64| v as f64 / 1000.0;
    Some((
        ms(h.value_at_quantile(0.50)),
        ms(h.value_at_quantile(0.95)),
        ms(h.value_at_quantile(0.99)),
        ms(h.max()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_zero_pps_uses_default() {
        assert_eq!(tick_interval(0), DEFAULT_INTERVAL);
    }

    #[test]
    fn interval_basic_and_extreme() {
        assert_eq!(tick_interval(20), Duration::from_millis(50));
        assert_eq!(tick_interval(1), Duration::from_secs(1));
        assert_eq!(tick_interval(u64::MAX), Duration::from_nanos(1));
    }

    #[test]
    fn workers_zero_clients() {
        assert!(worker_counts(0).is_empty());
    }

    #[test]
    fn workers_sum_and_bounds() {
        for n in [1usize, 2, 31, 32, 33, 100, 1000, 4097] {
            let c = worker_counts(n);
            assert_eq!(c.iter().sum::<usize>(), n);
            assert!(c.len() <= MAX_WORKERS);
            assert!(c.iter().all(|&x| x > 0));
            let (min, max) = (c.iter().min().unwrap(), c.iter().max().unwrap());
            assert!(max - min <= 1, "uneven split for {n}");
        }
        assert_eq!(worker_counts(1), vec![1]);
        assert_eq!(worker_counts(3), vec![1, 1, 1]);
    }

    #[test]
    fn rate_and_per_sec_edges() {
        assert_eq!(success_rate_pct(0, 0), 100.0);
        assert_eq!(success_rate_pct(50, 100), 50.0);
        assert_eq!(success_rate_pct(100, 100), 100.0);
        assert_eq!(per_sec(10, 0.0), 0.0);
        assert_eq!(per_sec(10, 2.0), 5.0);
    }

    #[test]
    fn mb_conversion() {
        assert_eq!(bytes_to_mb(0), 0.0);
        assert_eq!(bytes_to_mb(1024 * 1024), 1.0);
    }

    #[test]
    fn latency_empty_is_none() {
        assert!(latency_ms(&new_hist()).is_none());
    }

    #[test]
    fn latency_values_in_ms() {
        let mut h = new_hist();
        for v in [1000u64, 2000, 3000] {
            h.record(v).unwrap();
        }
        let (p50, p95, p99, max) = latency_ms(&h).unwrap();
        assert!((p50 - 2.0).abs() < 0.1);
        assert!(p95 >= p50 && p99 >= p95 && max >= p99);
        assert!((max - 3.0).abs() < 0.1);
    }

    #[test]
    fn hist_merge_and_overflow_rejected() {
        let mut a = new_hist();
        let mut b = new_hist();
        a.record(500).unwrap();
        b.record(1500).unwrap();
        a.add(b).unwrap();
        assert_eq!(a.len(), 2);
        assert!(a.record(100_000_000).is_err());
    }
}
