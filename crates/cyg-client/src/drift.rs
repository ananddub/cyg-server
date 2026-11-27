//! Rolling reconcile-drift telemetry (`classify_drift`).
//!
//! Tracks two scalars per reconcile:
//! - `ema`: persistent divergence component (`ema += (mag - ema) * 0.1`).
//! - `peak`: decaying max (`mag.max(peak * 0.9)`), capturing transient jitter spikes.

const DRIFT_EMA_ALPHA: f32 = 0.1;
const DRIFT_PEAK_DECAY: f32 = 0.9;
const FLOAT_NOISE: f32 = 1e-3;

#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftStatus {
    Matched = 0,
    Jitter = 1,
    Diverging = 2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Drift {
    pub ema: f32,
    pub peak: f32,
}

impl Drift {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one reconcile's max `|correction|` (`mag`) into the rolling telemetry.
    #[inline]
    pub fn update(&mut self, mag: f32) {
        if !mag.is_finite() {
            return;
        }
        let m = mag.abs();
        self.ema += (m - self.ema) * DRIFT_EMA_ALPHA;
        self.peak = m.max(self.peak * DRIFT_PEAK_DECAY);
    }

    /// Reset telemetry (call on hard resync / respawn).
    #[inline]
    pub fn reset(&mut self) {
        self.ema = 0.0;
        self.peak = 0.0;
    }

    /// Classify current drift against `tolerance` (defaults to `1e-3` float-noise floor).
    #[inline]
    pub fn classify(&self, tolerance: Option<f32>) -> DriftStatus {
        let floor = tolerance
            .filter(|&t| t.is_finite() && t > FLOAT_NOISE)
            .unwrap_or(FLOAT_NOISE);
        if self.ema >= floor {
            DriftStatus::Diverging
        } else if self.peak >= floor {
            DriftStatus::Jitter
        } else {
            DriftStatus::Matched
        }
    }
}
