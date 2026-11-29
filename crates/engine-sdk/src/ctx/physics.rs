use glam::{Vec2, Vec3};

use crate::abi::{
    RayHit, physics_raycast, physics_spawn_body, physics_step, physics3d_raycast,
    physics3d_spawn_body, physics3d_step,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Physics2dCtx;

impl Physics2dCtx {
    #[inline]
    pub fn ball(&self, id: i32, kind: i32, pos: Vec2, r: f32) -> bool {
        physics_spawn_body(id, kind, pos.x, pos.y, r)
    }

    #[inline]
    pub fn step(&self, dt: f32) {
        physics_step(dt);
    }

    #[inline]
    pub fn position(&self, id: i32) -> Option<Vec2> {
        crate::abi::physics_position(id).map(Vec2::from_array)
    }

    #[inline]
    pub fn ray(&self, origin: Vec2, dir: Vec2, max: f32) -> RayHit {
        physics_raycast(origin.x, origin.y, dir.x, dir.y, max)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Physics3dCtx;

impl Physics3dCtx {
    #[inline]
    pub fn ball(&self, id: i32, kind: i32, pos: Vec3, r: f32) -> bool {
        physics3d_spawn_body(id, kind, pos.x, pos.y, pos.z, r)
    }

    #[inline]
    pub fn step(&self, dt: f32) {
        physics3d_step(dt);
    }

    #[inline]
    pub fn position(&self, id: i32) -> Option<Vec3> {
        crate::abi::physics3d_position(id).map(Vec3::from_array)
    }

    #[inline]
    pub fn ray(&self, origin: Vec3, dir: Vec3, max: f32) -> RayHit {
        physics3d_raycast(origin.x, origin.y, origin.z, dir.x, dir.y, dir.z, max)
    }
}
