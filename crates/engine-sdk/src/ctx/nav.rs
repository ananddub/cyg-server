use crate::abi::{nav_find_path, nav_init_grid, nav_set_blocked};

#[derive(Debug, Clone, Copy, Default)]
pub struct NavCtx;

impl NavCtx {
    #[inline]
    pub fn init_grid(&self, w: i32, h: i32) -> bool {
        nav_init_grid(w, h)
    }

    #[inline]
    pub fn set_blocked(&self, x: i32, y: i32, blocked: bool) {
        nav_set_blocked(x, y, blocked);
    }

    #[inline]
    pub fn path(&self, sx: i32, sy: i32, gx: i32, gy: i32) -> Vec<i32> {
        nav_find_path(sx, sy, gx, gy)
    }

    #[inline]
    pub fn path_into(&self, sx: i32, sy: i32, gx: i32, gy: i32, out: &mut Vec<i32>) {
        crate::abi::nav_find_path_into(sx, sy, gx, gy, out);
    }
}
