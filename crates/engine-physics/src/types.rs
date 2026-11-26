//! Shared physics types, shapes, raycast hits, and collision events.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    Dynamic,
    Fixed,
    KinematicVelocity,
    KinematicPosition,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ColliderShape2D {
    Ball { radius: f32 },
    Cuboid { hx: f32, hy: f32 },
    CapsuleY { half_height: f32, radius: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ColliderShape3D {
    Ball { radius: f32 },
    Cuboid { hx: f32, hy: f32, hz: f32 },
    CapsuleY { half_height: f32, radius: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit2D {
    pub entity_id: Option<u32>,
    pub toi: f32,
    pub point: Vec2,
    pub normal: Vec2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit3D {
    pub entity_id: Option<u32>,
    pub toi: f32,
    pub point: Vec3,
    pub normal: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionPair {
    pub entity_a: u32,
    pub entity_b: u32,
    pub started: bool,
}
