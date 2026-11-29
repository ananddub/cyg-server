//! Shared deterministic 2D/3D kinematic helpers so client prediction matches server physics.

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// Deterministic 2D entity kinematics state.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable, Serialize, Deserialize)]
pub struct Body2D {
    pub pos: Vec2,
    pub vel: Vec2,
}

/// Deterministic 3D entity kinematics state.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default, Pod, Zeroable, Serialize, Deserialize)]
pub struct Body3D {
    pub pos: Vec3,
    pub vel: Vec3,
}

/// Advance a 2D body by `dt_sec` using normalized `wish_dir`, `max_speed`, and optional arena `half_extents`.
#[must_use]
pub fn step_kinematic_2d(
    mut body: Body2D,
    wish_dir: Vec2,
    max_speed: f32,
    dt_sec: f32,
    half_extents: Option<Vec2>,
) -> Body2D {
    if !dt_sec.is_finite() || dt_sec <= 0.0 || !max_speed.is_finite() {
        return body;
    }
    let dir = if wish_dir.length_squared() > 1.0 {
        wish_dir.normalize()
    } else {
        wish_dir
    };
    body.vel = dir * max_speed;
    body.pos += body.vel * dt_sec;
    if let Some(ext) = half_extents {
        body.pos = body.pos.clamp(-ext, ext);
    }
    body
}

/// Advance a 3D body by `dt_sec` using normalized `wish_dir`, `max_speed`, and optional arena `half_extents`.
#[must_use]
pub fn step_kinematic_3d(
    mut body: Body3D,
    wish_dir: Vec3,
    max_speed: f32,
    dt_sec: f32,
    half_extents: Option<Vec3>,
) -> Body3D {
    if !dt_sec.is_finite() || dt_sec <= 0.0 || !max_speed.is_finite() {
        return body;
    }
    let dir = if wish_dir.length_squared() > 1.0 {
        wish_dir.normalize()
    } else {
        wish_dir
    };
    body.vel = dir * max_speed;
    body.pos += body.vel * dt_sec;
    if let Some(ext) = half_extents {
        body.pos = body.pos.clamp(-ext, ext);
    }
    body
}

/// Euclidean drift between predicted and authoritative 2D positions.
#[inline]
#[must_use]
pub fn drift_2d(predicted: Vec2, authoritative: Vec2) -> f32 {
    predicted.distance(authoritative)
}

/// Euclidean drift between predicted and authoritative 3D positions.
#[inline]
#[must_use]
pub fn drift_3d(predicted: Vec3, authoritative: Vec3) -> f32 {
    predicted.distance(authoritative)
}
