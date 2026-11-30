//! Rapier 2D & 3D authoritative physics, JSON map loader, raycasting, and ECS sync.

pub mod map_json;
pub mod skeleton;
pub mod types;
pub mod world2d;
pub mod world3d;

pub use map_json::{MapBody2D, MapBody3D, MapLevel2D, MapLevel3D, PhysicsError, TileGrid2D};
pub use skeleton::{
    BONE_CHEST, BONE_HEAD, BONE_LEFT_CALF, BONE_LEFT_FOREARM, BONE_LEFT_THIGH,
    BONE_LEFT_UPPER_ARM, BONE_NECK, BONE_PELVIS, BONE_RIGHT_CALF, BONE_RIGHT_FOREARM,
    BONE_RIGHT_THIGH, BONE_RIGHT_UPPER_ARM, BONE_ROOT, BONE_SPINE,
    BoneHistoryBuffer, BoneHitbox, BoneRayHit, BoneTransform, HitboxShape,
    SkeletonPose, SkeletalLagCompensator,
};
pub use types::{BodyKind, ColliderShape2D, ColliderShape3D, CollisionPair, RayHit2D, RayHit3D};
pub use world2d::{BodySnapshot2D, PhysicsWorld2D};
pub use world3d::{BodySnapshot3D, PhysicsWorld3D};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_edge;
