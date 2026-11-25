use std::sync::LazyLock;
use std::time::Duration;
use quanta::Clock;

static CLOCK: LazyLock<Clock> = LazyLock::new(Clock::new);
static EPOCH_RAW: LazyLock<u64> = LazyLock::new(|| CLOCK.raw());

/// High-resolution monotonic nanoseconds since process clock initialization (via `quanta` RDTSC).
#[inline]
pub fn mono_ns() -> u64 {
    CLOCK.delta_as_nanos(*EPOCH_RAW, CLOCK.raw())
}

pub fn tick_period(tick_hz: f64) -> Duration {
    Duration::from_nanos((1e9 / tick_hz.max(1.0)) as u64)
}
