use crate::bindings::cyg::game::host::{finish_match, host_random_u32, kick_player, room_id};
use crate::ctx::{NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, Spatial2dCtx, Spatial3dCtx};

#[derive(Debug, Clone, Copy, Default)]
pub struct RoomContext;

impl RoomContext {
    #[inline]
    pub fn net(&self) -> NetCtx {
        NetCtx
    }

    #[inline]
    pub fn s2d(&self) -> Spatial2dCtx {
        Spatial2dCtx
    }

    #[inline]
    pub fn s3d(&self) -> Spatial3dCtx {
        Spatial3dCtx
    }

    #[inline]
    pub fn p2d(&self) -> Physics2dCtx {
        Physics2dCtx
    }

    #[inline]
    pub fn p3d(&self) -> Physics3dCtx {
        Physics3dCtx
    }

    #[inline]
    pub fn nav(&self) -> NavCtx {
        NavCtx
    }

    #[inline]
    pub fn id(&self) -> String {
        room_id()
    }

    #[inline]
    pub fn kick(&self, pid: i32) {
        kick_player(pid);
    }

    #[inline]
    pub fn win(&self, pid: i32) {
        finish_match(pid);
    }

    #[inline]
    pub fn rand(&self) -> u32 {
        host_random_u32()
    }
}
