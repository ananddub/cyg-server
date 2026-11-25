//! Rapier 2D & 3D authoritative physics, JSON map loader, raycasting, and ECS sync.

pub mod map_json;
pub mod types;
pub mod world2d;
pub mod world3d;

pub use map_json::{MapBody2D, MapBody3D, MapLevel2D, MapLevel3D, PhysicsError, TileGrid2D};
pub use types::{BodyKind, ColliderShape2D, ColliderShape3D, CollisionPair, RayHit2D, RayHit3D};
pub use world2d::PhysicsWorld2D;
pub use world3d::PhysicsWorld3D;

#[cfg(test)]
mod tests;
