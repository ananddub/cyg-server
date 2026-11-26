//! Fixed-timestep clock (`quanta` RDTSC + `spin_sleep` paced) and `bevy_ecs` tick schedule runner.

use std::time::Duration;

use bevy_ecs::prelude::*;
use bevy_ecs::query::QueryState;
use bevy_ecs::schedule::Schedule;
use quanta::Instant;

use crate::StepContext;
use crate::components::PendingDespawn;

/// Fixed-frequency simulation clock with jitter-free `spin_sleep` frame pacing.
pub struct FixedClock {
    pub tick_rate: u32,
    pub current_tick: u64,
    pub step_duration: Duration,
    next_deadline: Instant,
}

impl FixedClock {
    pub fn new(tick_rate: u32) -> Self {
        assert!(tick_rate > 0, "FixedClock::new: tick_rate must be > 0");
        let step_duration = Duration::from_secs_f64(1.0 / tick_rate as f64);
        Self {
            tick_rate,
            current_tick: 0,
            step_duration,
            next_deadline: Instant::now() + step_duration,
        }
    }

    /// Advance the tick counter and produce the [`StepContext`] for this frame.
    #[inline]
    pub fn advance(&mut self) -> StepContext {
        self.current_tick += 1;
        let dt = self.step_duration.as_secs_f32();
        let dt_ms = self.step_duration.as_secs_f64() * 1000.0;
        StepContext {
            dt,
            dt_ms,
            tick: self.current_tick,
        }
    }

    /// Sleep until the next tick deadline using `spin_sleep` for sub-millisecond accuracy.
    /// If the simulation fell behind, resets the deadline to avoid spiral-of-death bursts.
    pub fn pace(&mut self) {
        let now = Instant::now();
        if self.next_deadline > now {
            spin_sleep::sleep(self.next_deadline - now);
            self.next_deadline += self.step_duration;
        } else {
            self.next_deadline = now + self.step_duration;
        }
    }
}

/// Executes ECS systems per tick and safely cleans up `PendingDespawn` entities.
pub struct TickRunner {
    pub world: World,
    schedule: Schedule,
    despawn_query: QueryState<(Entity, &'static PendingDespawn)>,
    scratch: Vec<Entity>,
}

impl Default for TickRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl TickRunner {
    pub fn new() -> Self {
        let mut world = World::new();
        let despawn_query = world.query_filtered::<(Entity, &PendingDespawn), ()>();
        Self {
            world,
            schedule: Schedule::default(),
            despawn_query,
            scratch: Vec::new(),
        }
    }

    pub fn add_system<M>(&mut self, system: impl IntoSystemConfigs<M>) {
        self.schedule.add_systems(system);
    }

    #[inline]
    pub fn tick(&mut self) {
        self.schedule.run(&mut self.world);
        self.cleanup_despawns();
    }

    fn cleanup_despawns(&mut self) {
        self.scratch.clear();
        {
            let world = &self.world;
            for (entity, _) in self.despawn_query.iter(world) {
                self.scratch.push(entity);
            }
        }
        for &entity in &self.scratch {
            self.world.despawn(entity);
        }
    }
}
