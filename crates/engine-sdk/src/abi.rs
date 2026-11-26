//! Core WASM (`env`) host ABI bindings for `engine-sdk`, with native host stubs for `cargo test`.

#[derive(Debug, Clone, Copy, Default)]
pub struct RayHit {
    pub hit: bool,
    pub entity_id: i32,
    pub toi: f32,
}

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn host_send_to(player_id: i32, reliable: i32, ptr: *const u8, len: i32);
    fn host_broadcast(reliable: i32, ptr: *const u8, len: i32);
    fn host_send_msg(
        player_id: i32,
        kind_ptr: *const u8,
        kind_len: i32,
        ptr: *const u8,
        len: i32,
    );
    fn host_emit_msg(kind_ptr: *const u8, kind_len: i32, ptr: *const u8, len: i32);
    fn host_sync_state(reliable: i32, ptr: *const u8, len: i32);
    fn host_sync_timed(
        player_id: i32,
        s_now_ms: u32,
        input_seq: u32,
        reliable: i32,
        ptr: *const u8,
        len: i32,
    );
    #[link_name = "host_random_u32"]
    fn raw_random_u32() -> u32;
    fn host_room_id(out_ptr: *mut u8, max_len: i32) -> i32;
    fn host_kick_player(player_id: i32);
    fn host_finish_match(winner_id: i32);
    fn host_spatial_upsert(entity_id: i32, x: f32, y: f32);
    fn host_spatial_remove(entity_id: i32);
    fn host_spatial_query(
        x: f32,
        y: f32,
        radius: f32,
        out_ptr: *mut i32,
        max_results: i32,
    ) -> i32;
    fn host_spatial3d_upsert(entity_id: i32, x: f32, y: f32, z: f32);
    fn host_spatial3d_remove(entity_id: i32);
    fn host_spatial3d_query(
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        out_ptr: *mut i32,
        max_results: i32,
    ) -> i32;
    fn host_physics_spawn_body(entity_id: i32, kind: i32, x: f32, y: f32, radius: f32) -> i32;
    fn host_physics_step(dt: f32);
    fn host_physics3d_spawn_body(
        entity_id: i32,
        kind: i32,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
    ) -> i32;
    fn host_physics3d_step(dt: f32);
    fn host_nav_init_grid(w: i32, h: i32) -> i32;
    fn host_nav_set_blocked(x: i32, y: i32, blocked: i32);
    fn host_nav_find_path(
        sx: i32,
        sy: i32,
        gx: i32,
        gy: i32,
        out_ptr: *mut i32,
        max_points: i32,
    ) -> i32;
    fn host_clock_ticks() -> i32;
    fn host_clock_ms() -> f64;
    fn host_client_rtt(player_id: i32) -> f32;
    fn host_client_jitter(player_id: i32) -> f32;
    fn host_rewind_record(entity_id: i32, x: f32, y: f32, z: f32);
    fn host_rewind_sample(entity_id: i32, target_tick: f32, out_ptr: *mut f32) -> i32;
    fn host_rewind_at_rtt(
        entity_id: i32,
        player_id: i32,
        tick_rate: f32,
        out_ptr: *mut f32,
    ) -> i32;
    fn host_rewind_remove(entity_id: i32);
    fn host_register_schema(ptr: *const u8, len: i32);
    fn host_allow_reconnection(player_id: i32, seconds: i32);
    fn host_physics_position(entity_id: i32, out_ptr: *mut f32) -> i32;
    fn host_physics3d_position(entity_id: i32, out_ptr: *mut f32) -> i32;
    fn host_voice_set_position(player_id: i32, x: f32, y: f32, z: f32);
    fn host_voice_set_mute(player_id: i32, muted: i32);
    fn host_voice_set_deafened(player_id: i32, deafened: i32);
    fn host_voice_set_peer_mute(listener_id: i32, speaker_id: i32, muted: i32);
}

#[cfg(not(target_arch = "wasm32"))]
mod stubs {
    pub(super) unsafe fn host_send_to(_: i32, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_broadcast(_: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_send_msg(_: i32, _: *const u8, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_emit_msg(_: *const u8, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_sync_state(_: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn host_sync_timed(_: i32, _: u32, _: u32, _: i32, _: *const u8, _: i32) {}
    pub(super) unsafe fn raw_random_u32() -> u32 {
        0
    }
    pub(super) unsafe fn host_room_id(_: *mut u8, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_kick_player(_: i32) {}
    pub(super) unsafe fn host_finish_match(_: i32) {}
    pub(super) unsafe fn host_spatial_upsert(_: i32, _: f32, _: f32) {}
    pub(super) unsafe fn host_spatial_remove(_: i32) {}
    pub(super) unsafe fn host_spatial_query(_: f32, _: f32, _: f32, _: *mut i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_spatial3d_upsert(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_spatial3d_remove(_: i32) {}
    pub(super) unsafe fn host_spatial3d_query(
        _: f32,
        _: f32,
        _: f32,
        _: f32,
        _: *mut i32,
        _: i32,
    ) -> i32 {
        0
    }
    pub(super) unsafe fn host_physics_spawn_body(_: i32, _: i32, _: f32, _: f32, _: f32) -> i32 {
        1
    }
    pub(super) unsafe fn host_physics_step(_: f32) {}
    pub(super) unsafe fn host_physics3d_spawn_body(
        _: i32,
        _: i32,
        _: f32,
        _: f32,
        _: f32,
        _: f32,
    ) -> i32 {
        1
    }
    pub(super) unsafe fn host_physics3d_step(_: f32) {}
    pub(super) unsafe fn host_nav_init_grid(_: i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_nav_set_blocked(_: i32, _: i32, _: i32) {}
    pub(super) unsafe fn host_nav_find_path(_: i32, _: i32, _: i32, _: i32, _: *mut i32, _: i32) -> i32 {
        0
    }
    pub(super) unsafe fn host_clock_ticks() -> i32 {
        0
    }
    pub(super) unsafe fn host_clock_ms() -> f64 {
        0.0
    }
    pub(super) unsafe fn host_client_rtt(_: i32) -> f32 {
        0.0
    }
    pub(super) unsafe fn host_client_jitter(_: i32) -> f32 {
        0.0
    }
    pub(super) unsafe fn host_rewind_record(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_rewind_sample(_: i32, _: f32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_rewind_at_rtt(_: i32, _: i32, _: f32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_rewind_remove(_: i32) {}
    pub(super) unsafe fn host_register_schema(_: *const u8, _: i32) {}
    pub(super) unsafe fn host_allow_reconnection(_: i32, _: i32) {}
    pub(super) unsafe fn host_physics_position(_: i32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_physics3d_position(_: i32, _: *mut f32) -> i32 {
        0
    }
    pub(super) unsafe fn host_voice_set_position(_: i32, _: f32, _: f32, _: f32) {}
    pub(super) unsafe fn host_voice_set_mute(_: i32, _: i32) {}
    pub(super) unsafe fn host_voice_set_deafened(_: i32, _: i32) {}
    pub(super) unsafe fn host_voice_set_peer_mute(_: i32, _: i32, _: i32) {}
}

#[cfg(not(target_arch = "wasm32"))]
use stubs::*;

#[inline]
pub fn send_to(player_id: i32, reliable: bool, data: &[u8]) {
    unsafe { host_send_to(player_id, i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn broadcast(reliable: bool, data: &[u8]) {
    unsafe { host_broadcast(i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn host_send_delta(data: &[u8]) {
    broadcast(false, data);
}

#[inline]
pub fn send_msg(player_id: i32, kind: &str, data: &[u8]) {
    let k = kind.as_bytes();
    unsafe {
        host_send_msg(
            player_id,
            k.as_ptr(),
            k.len() as i32,
            data.as_ptr(),
            data.len() as i32,
        );
    }
}

#[inline]
pub fn emit_msg(kind: &str, data: &[u8]) {
    let k = kind.as_bytes();
    unsafe { host_emit_msg(k.as_ptr(), k.len() as i32, data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn sync_state(reliable: bool, data: &[u8]) {
    unsafe { host_sync_state(i32::from(reliable), data.as_ptr(), data.len() as i32) };
}

#[inline]
pub fn sync_timed(player_id: i32, s_now_ms: u32, input_seq: u32, reliable: bool, data: &[u8]) {
    unsafe {
        host_sync_timed(
            player_id,
            s_now_ms,
            input_seq,
            i32::from(reliable),
            data.as_ptr(),
            data.len() as i32,
        );
    }
}

#[inline]
pub fn host_random_u32() -> u32 {
    unsafe { raw_random_u32() }
}

pub fn room_id() -> String {
    let mut buf = vec![0u8; 128];
    let n = unsafe { host_room_id(buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    buf.truncate(n as usize);
    String::from_utf8_lossy(&buf).into_owned()
}

#[inline]
pub fn kick_player(player_id: i32) {
    unsafe { host_kick_player(player_id) };
}

#[inline]
pub fn finish_match(winner_id: i32) {
    unsafe { host_finish_match(winner_id) };
}

#[inline]
pub fn spatial_upsert(entity_id: i32, x: f32, y: f32) {
    unsafe { host_spatial_upsert(entity_id, x, y) };
}

#[inline]
pub fn spatial_remove(entity_id: i32) {
    unsafe { host_spatial_remove(entity_id) };
}

#[inline]
pub fn spatial_nearest_count(x: f32, y: f32, radius: f32) -> i32 {
    unsafe { host_spatial_query(x, y, radius, std::ptr::null_mut(), 0) }
}

#[inline]
pub fn spatial3d_upsert(entity_id: i32, x: f32, y: f32, z: f32) {
    unsafe { host_spatial3d_upsert(entity_id, x, y, z) };
}

#[inline]
pub fn spatial3d_remove(entity_id: i32) {
    unsafe { host_spatial3d_remove(entity_id) };
}

#[inline]
pub fn spatial3d_nearest_count(x: f32, y: f32, z: f32, radius: f32) -> i32 {
    unsafe { host_spatial3d_query(x, y, z, radius, std::ptr::null_mut(), 0) }
}

#[inline]
pub fn physics_spawn_body(entity_id: i32, kind: i32, x: f32, y: f32, radius: f32) -> bool {
    unsafe { host_physics_spawn_body(entity_id, kind, x, y, radius) != 0 }
}

#[inline]
pub fn physics_step(dt: f32) {
    unsafe { host_physics_step(dt) };
}

#[inline]
pub fn physics_raycast(_ox: f32, _oy: f32, _dx: f32, _dy: f32, _max_toi: f32) -> RayHit {
    RayHit::default()
}

#[inline]
pub fn physics3d_spawn_body(
    entity_id: i32,
    kind: i32,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
) -> bool {
    unsafe { host_physics3d_spawn_body(entity_id, kind, x, y, z, radius) != 0 }
}

#[inline]
pub fn physics3d_step(dt: f32) {
    unsafe { host_physics3d_step(dt) };
}

#[inline]
pub fn physics3d_raycast(
    _ox: f32,
    _oy: f32,
    _oz: f32,
    _dx: f32,
    _dy: f32,
    _dz: f32,
    _max_toi: f32,
) -> RayHit {
    RayHit::default()
}

#[inline]
pub fn nav_init_grid(w: i32, h: i32) -> bool {
    unsafe { host_nav_init_grid(w, h) != 0 }
}

#[inline]
pub fn nav_set_blocked(x: i32, y: i32, blocked: bool) {
    unsafe { host_nav_set_blocked(x, y, i32::from(blocked)) };
}

pub fn nav_find_path(sx: i32, sy: i32, gx: i32, gy: i32) -> Vec<i32> {
    let mut buf = vec![0i32; 256];
    let pts = unsafe { host_nav_find_path(sx, sy, gx, gy, buf.as_mut_ptr(), 128) };
    if pts <= 0 {
        return Vec::new();
    }
    buf.truncate((pts as usize) * 2);
    buf
}

#[inline]
pub fn clock_ticks() -> i32 {
    unsafe { host_clock_ticks() }
}

#[inline]
pub fn clock_ms() -> f64 {
    unsafe { host_clock_ms() }
}

#[inline]
pub fn client_rtt(player_id: i32) -> f32 {
    unsafe { host_client_rtt(player_id) }
}

#[inline]
pub fn client_jitter(player_id: i32) -> f32 {
    unsafe { host_client_jitter(player_id) }
}

#[inline]
pub fn rewind_record(entity_id: i32, x: f32, y: f32, z: f32) {
    unsafe { host_rewind_record(entity_id, x, y, z) };
}

#[inline]
pub fn rewind_sample(entity_id: i32, target_tick: f32) -> Option<[f32; 3]> {
    let mut out = [0.0f32; 3];
    if unsafe { host_rewind_sample(entity_id, target_tick, out.as_mut_ptr()) } != 0 {
        Some(out)
    } else {
        None
    }
}

#[inline]
pub fn rewind_at_rtt(entity_id: i32, player_id: i32, tick_rate: f32) -> Option<[f32; 3]> {
    let mut out = [0.0f32; 3];
    if unsafe { host_rewind_at_rtt(entity_id, player_id, tick_rate, out.as_mut_ptr()) } != 0 {
        Some(out)
    } else {
        None
    }
}

#[inline]
pub fn rewind_remove(entity_id: i32) {
    unsafe { host_rewind_remove(entity_id) };
}

#[inline]
pub fn voice_set_position(player_id: i32, x: f32, y: f32, z: f32) {
    unsafe { host_voice_set_position(player_id, x, y, z) };
}

#[inline]
pub fn voice_set_mute(player_id: i32, muted: bool) {
    unsafe { host_voice_set_mute(player_id, muted as i32) };
}

#[inline]
pub fn voice_set_deafened(player_id: i32, deafened: bool) {
    unsafe { host_voice_set_deafened(player_id, deafened as i32) };
}

#[inline]
pub fn voice_set_peer_mute(listener_id: i32, speaker_id: i32, muted: bool) {
    unsafe { host_voice_set_peer_mute(listener_id, speaker_id, muted as i32) };
}

/// Publish the schema descriptor (`id:kind:name,...`) sent to joining clients.
pub fn register_schema(descriptor: &str) {
    unsafe { host_register_schema(descriptor.as_ptr(), descriptor.len() as i32) };
}

/// Hold a dropped player's seat for `seconds` (call from `on_drop`).
#[inline]
pub fn allow_reconnection(player_id: i32, seconds: i32) {
    unsafe { host_allow_reconnection(player_id, seconds) };
}

/// Authoritative position of a 2D physics body.
#[inline]
pub fn physics_position(entity_id: i32) -> Option<[f32; 2]> {
    let mut out = [0.0f32; 2];
    (unsafe { host_physics_position(entity_id, out.as_mut_ptr()) } != 0).then_some(out)
}

/// Authoritative position of a 3D physics body.
#[inline]
pub fn physics3d_position(entity_id: i32) -> Option<[f32; 3]> {
    let mut out = [0.0f32; 3];
    (unsafe { host_physics3d_position(entity_id, out.as_mut_ptr()) } != 0).then_some(out)
}
