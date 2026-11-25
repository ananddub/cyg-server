use crate::bindings::cyg::game::host::{
    spatial_nearest_count, spatial_remove, spatial_upsert, spatial3d_nearest_count,
    spatial3d_remove, spatial3d_upsert,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Spatial2dCtx;

impl Spatial2dCtx {
    #[inline]
    pub fn set(&self, id: i32, x: f32, y: f32) {
        spatial_upsert(id, x, y);
    }

    #[inline]
    pub fn del(&self, id: i32) {
        spatial_remove(id);
    }

    #[inline]
    pub fn near(&self, x: f32, y: f32, r: f32) -> i32 {
        spatial_nearest_count(x, y, r)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Spatial3dCtx;

impl Spatial3dCtx {
    #[inline]
    pub fn set(&self, id: i32, x: f32, y: f32, z: f32) {
        spatial3d_upsert(id, x, y, z);
    }

    #[inline]
    pub fn del(&self, id: i32) {
        spatial3d_remove(id);
    }

    #[inline]
    pub fn near(&self, x: f32, y: f32, z: f32, r: f32) -> i32 {
        spatial3d_nearest_count(x, y, z, r)
    }
}
