use crate::abi::{
    RayHit, physics_raycast, physics_spawn_body, physics_step, physics3d_raycast,
    physics3d_spawn_body, physics3d_step,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Physics2dCtx;

impl Physics2dCtx {
    #[inline]
    pub fn ball(&self, id: i32, kind: i32, x: f32, y: f32, r: f32) -> bool {
        physics_spawn_body(id, kind, x, y, r)
    }

    #[inline]
    pub fn step(&self, dt: f32) {
        physics_step(dt);
    }

    #[inline]
    pub fn position(&self, id: i32) -> Option<[f32; 2]> {
        crate::abi::physics_position(id)
    }

    #[inline]
    pub fn ray(&self, ox: f32, oy: f32, dx: f32, dy: f32, max: f32) -> RayHit {
        physics_raycast(ox, oy, dx, dy, max)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Physics3dCtx;

impl Physics3dCtx {
    #[inline]
    pub fn ball(&self, id: i32, kind: i32, x: f32, y: f32, z: f32, r: f32) -> bool {
        physics3d_spawn_body(id, kind, x, y, z, r)
    }

    #[inline]
    pub fn step(&self, dt: f32) {
        physics3d_step(dt);
    }

    #[inline]
    pub fn position(&self, id: i32) -> Option<[f32; 3]> {
        crate::abi::physics3d_position(id)
    }

    #[inline]
    pub fn ray(
        &self,
        ox: f32,
        oy: f32,
        oz: f32,
        dx: f32,
        dy: f32,
        dz: f32,
        max: f32,
    ) -> RayHit {
        physics3d_raycast(ox, oy, oz, dx, dy, dz, max)
    }
}
