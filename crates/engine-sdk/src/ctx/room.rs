use crate::abi::{
    client_jitter, client_rtt, clock_ms, clock_ticks, finish_match, host_random_u32, kick_player,
    rewind_at_rtt, rewind_record, rewind_remove, rewind_sample, room_id,
};
use crate::ctx::{NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, Spatial2dCtx, Spatial3dCtx, VoiceCtx};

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
    pub fn voice(&self) -> VoiceCtx {
        VoiceCtx
    }

    #[inline]
    pub fn id(&self) -> String {
        room_id()
    }

    #[inline]
    pub fn kick(&self, pid: i32) {
        kick_player(pid);
    }

    /// Hold a dropped player's seat for `seconds` (call from `on_drop`).
    #[inline]
    pub fn allow_reconnection(&self, pid: i32, seconds: i32) {
        crate::abi::allow_reconnection(pid, seconds);
    }

    #[inline]
    pub fn win(&self, pid: i32) {
        finish_match(pid);
    }

    #[inline]
    pub fn rand(&self) -> u32 {
        host_random_u32()
    }

    #[inline]
    pub fn clock_ticks(&self) -> i32 {
        clock_ticks()
    }

    #[inline]
    pub fn clock_ms(&self) -> f64 {
        clock_ms()
    }

    #[inline]
    pub fn rtt(&self, pid: i32) -> f32 {
        client_rtt(pid)
    }

    #[inline]
    pub fn jitter(&self, pid: i32) -> f32 {
        client_jitter(pid)
    }

    #[inline]
    pub fn rewind_record(&self, entity_id: i32, x: f32, y: f32, z: f32) {
        rewind_record(entity_id, x, y, z);
    }

    #[inline]
    pub fn rewind_sample(&self, entity_id: i32, target_tick: f32) -> Option<[f32; 3]> {
        rewind_sample(entity_id, target_tick)
    }

    #[inline]
    pub fn rewind_at_rtt(&self, entity_id: i32, pid: i32, tick_rate: f32) -> Option<[f32; 3]> {
        rewind_at_rtt(entity_id, pid, tick_rate)
    }

    #[inline]
    pub fn rewind_remove(&self, entity_id: i32) {
        rewind_remove(entity_id);
    }
}
