//! Core simulation traits, tick timing, deterministic RNG, inputs, rate limiting, and rewind.

pub mod components;
pub mod hitbox;
pub mod input;
pub mod rate_limit;
pub mod rewind;
pub mod rng;
pub mod tick;

pub use components::*;
pub use input::{InputData, PlayerInput, PlayerInputBuffer};
pub use rate_limit::{MessageRateLimits, RateDecision};
pub use hitbox::{Hitbox, Shape};
pub use rewind::{
    EntityHistory, MAX_HITBOXES, MAX_REWIND_ENTITIES, MAX_WALLS, RayHit, RewindManager,
    TransformSnapshot,
};
pub use rng::RoomRng;
pub use tick::{FixedClock, TickRunner};

/// Stack-optimized session identifier (`<= 23` bytes inline, zero heap allocation).
pub type SessionId = smol_str::SmolStr;

#[derive(Debug, Clone, Copy)]
pub struct StepContext {
    pub dt: f32,
    pub dt_ms: f64,
    pub tick: u64,
}

pub trait Room {
    fn on_create(&mut self);
    fn on_join(&mut self, session_id: &SessionId);
    fn on_tick(&mut self, ctx: StepContext);
    fn on_input(&mut self, session_id: &SessionId, input: PlayerInput);
    fn on_leave(&mut self, session_id: &SessionId);
    fn on_dispose(&mut self);
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod hitbox_tests;
