//! Deterministic fixed-timestep accumulator shared by server rooms and client prediction.

/// Fixed-timestep accumulator with spiral-of-death clamping and render interpolation `alpha`.
#[derive(Debug, Clone, Copy)]
pub struct FixedTimestep {
    fixed_dt: f32,
    accumulator: f32,
    max_substeps: u32,
    tick: u64,
}

impl FixedTimestep {
    /// Create a fixed timestep running at `hz` ticks per second (clamped to `>= 1`).
    #[must_use]
    pub fn from_hz(hz: u32) -> Self {
        let hz = hz.max(1);
        Self {
            fixed_dt: 1.0 / (hz as f32),
            accumulator: 0.0,
            max_substeps: 8,
            tick: 0,
        }
    }

    /// Override the maximum simulation substeps allowed per frame.
    #[must_use]
    pub fn with_max_substeps(mut self, max_substeps: u32) -> Self {
        self.max_substeps = max_substeps.max(1);
        self
    }

    /// Fixed delta time in seconds for each simulation step.
    #[must_use]
    pub const fn fixed_dt(&self) -> f32 {
        self.fixed_dt
    }

    /// Total fixed ticks executed so far.
    #[must_use]
    pub const fn tick(&self) -> u64 {
        self.tick
    }

    /// Normalized remainder `[0.0, 1.0)` for interpolating between previous and current state.
    #[must_use]
    pub fn alpha(&self) -> f32 {
        (self.accumulator / self.fixed_dt).clamp(0.0, 1.0)
    }

    /// Advance by frame `dt_sec`, invoking `step_fn(fixed_dt, tick)` zero or more times.
    /// Returns the number of fixed steps executed.
    pub fn advance(&mut self, dt_sec: f32, mut step_fn: impl FnMut(f32, u64)) -> u32 {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return 0;
        }
        let max_frame = self.fixed_dt * (self.max_substeps as f32);
        self.accumulator += dt_sec.min(max_frame);

        let mut steps = 0;
        while self.accumulator >= self.fixed_dt && steps < self.max_substeps {
            step_fn(self.fixed_dt, self.tick);
            self.accumulator -= self.fixed_dt;
            self.tick += 1;
            steps += 1;
        }
        steps
    }

    /// Reset accumulator and tick counter.
    pub fn reset(&mut self) {
        self.accumulator = 0.0;
        self.tick = 0;
    }
}
