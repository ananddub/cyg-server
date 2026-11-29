use glam::{Vec2, Vec3};

use crate::abi::{
    interest_budget, interest_observe, interest_set, spatial_nearest_count, spatial_remove,
    spatial_upsert, spatial3d_nearest_count, spatial3d_remove, spatial3d_upsert,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Spatial2dCtx;

impl Spatial2dCtx {
    #[inline]
    pub fn set(&self, id: i32, pos: Vec2) {
        spatial_upsert(id, pos.x, pos.y);
    }

    #[inline]
    pub fn del(&self, id: i32) {
        spatial_remove(id);
    }

    #[inline]
    pub fn near(&self, pos: Vec2, r: f32) -> i32 {
        spatial_nearest_count(pos.x, pos.y, r)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Spatial3dCtx;

impl Spatial3dCtx {
    #[inline]
    pub fn set(&self, id: i32, pos: Vec3) {
        spatial3d_upsert(id, pos.x, pos.y, pos.z);
    }

    #[inline]
    pub fn del(&self, id: i32) {
        spatial3d_remove(id);
    }

    #[inline]
    pub fn near(&self, pos: Vec3, r: f32) -> i32 {
        spatial3d_nearest_count(pos.x, pos.y, pos.z, r)
    }
}

/// Area-of-Interest (AOI) state-sync filtering & per-tick byte budget controller (`ctx.interest()`).
#[derive(Debug, Clone, Copy, Default)]
pub struct InterestCtx;

impl InterestCtx {
    /// Update `entity_id`'s 2D AOI position.
    #[inline]
    pub fn set(&self, entity_id: i32, pos: Vec2) {
        interest_set(entity_id, pos.x, pos.y);
    }

    /// Set `client`'s AOI observer position and radius (`0.0` = server default `view_radius`).
    #[inline]
    pub fn observe(&self, client: crate::Client, pos: Vec2, radius: f32) {
        interest_observe(client.id(), pos.x, pos.y, radius);
    }

    /// Limit unreliable AOI state updates to `bytes` per player per tick (`0` = unlimited).
    #[inline]
    pub fn budget(&self, bytes: i32) {
        interest_budget(bytes);
    }
}
