//! Core ECS components with zero-boilerplate `derive_more` & `glam` SIMD math.

use bevy_ecs::prelude::*;
use derive_more::{Add, Deref, Display, From, Into};
use glam::{Vec2, Vec3};

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash, From, Into, Display)]
pub struct EntityId(pub u32);

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, From, Into, Deref, Add)]
pub struct Position2D(pub Vec2);

impl Position2D {
    pub fn new(x: f32, y: f32) -> Self {
        Self(Vec2::new(x, y))
    }
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, From, Into, Deref, Add)]
pub struct Position3D(pub Vec3);

impl Position3D {
    pub fn new(x: f32, y: f32, z: f32) -> Self {
        Self(Vec3::new(x, y, z))
    }
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, From, Into, Deref, Add)]
pub struct Velocity(pub Vec3);

impl Velocity {
    pub fn new(vx: f32, vy: f32, vz: f32) -> Self {
        Self(Vec3::new(vx, vy, vz))
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerControlled {
    pub client_id: u64,
}

#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Health {
    pub current: f32,
    pub max: f32,
}

impl Health {
    pub fn new(max: f32) -> Self {
        Self { current: max, max }
    }

    pub fn take_damage(&mut self, amount: f32) -> bool {
        self.current = (self.current - amount).clamp(0.0, self.max);
        self.is_dead()
    }

    pub fn is_dead(&self) -> bool {
        self.current <= 0.0
    }
}

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PendingDespawn;
