use crate::bindings::cyg::game::host::nav_find_path;

#[derive(Debug, Clone, Copy, Default)]
pub struct NavCtx;

impl NavCtx {
    #[inline]
    pub fn path(&self, sx: i32, sy: i32, gx: i32, gy: i32) -> Vec<i32> {
        nav_find_path(sx, sy, gx, gy)
    }
}
