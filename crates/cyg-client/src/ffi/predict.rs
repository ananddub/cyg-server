//! Predicting the player's own entity with a movement function the host runs.
//!
//! Each frame, and before sending a command: if `cyg_client_prediction_server`
//! reports a new revision, apply every pending command (`cyg_client_pending_command`)
//! to those values and hand the result to `cyg_client_correct_prediction`. After
//! sending a command, apply it to `cyg_client_predicted` and store the result with
//! `cyg_client_set_predicted`. Draw `cyg_client_prediction_view`.
//!
//! Value arrays hold one `f32` per field, in the order the fields were added.

use std::slice;

use super::{ffi_mut, ffi_ref, read_slice};
use crate::core::ClientState;
use crate::interpolation::{Blend, FieldRule};

/// Copy `values` to `out` if it holds them all; returns their number.
unsafe fn write_values(values: &[f32], out: *mut f32, cap: i32) -> i32 {
    if !out.is_null() && cap >= values.len() as i32 {
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), out, values.len()) };
    }
    values.len() as i32
}

unsafe fn read_values<'a>(ptr: *const f32, count: i32) -> &'a [f32] {
    if ptr.is_null() || count <= 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(ptr, count as usize) }
    }
}

/// Predict `entity_id`; name its fields with `cyg_client_predict_field`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_predict(ptr: *mut ClientState, entity_id: i32) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.predict(entity_id, Vec::new());
    }
}

/// Add a field to the prediction; `angle_turn` and `snap` as in
/// `cyg_client_interpolate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_predict_field(
    ptr: *mut ClientState,
    name_ptr: *const u8,
    name_len: i32,
    angle_turn: f32,
    snap: f32,
) {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return;
    };
    let Ok(name) = std::str::from_utf8(unsafe { read_slice(name_ptr, name_len) }) else {
        return;
    };
    let blend = if angle_turn > 0.0 {
        Blend::Angle { turn: angle_turn }
    } else {
        Blend::Linear
    };
    st.predict_field(name, FieldRule { blend, snap });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_stop_predicting(ptr: *mut ClientState) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.stop_predicting();
    }
}

/// The server's values and their revision. Returns their number, `0` until known.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_prediction_server(
    ptr: *const ClientState,
    out_ptr: *mut f32,
    out_cap: i32,
    out_revision: *mut u32,
) -> i32 {
    let Some((values, revision)) = unsafe { ptr.as_ref() }.and_then(|st| st.prediction_server())
    else {
        return 0;
    };
    if !out_revision.is_null() {
        unsafe { *out_revision = revision };
    }
    unsafe { write_values(values, out_ptr, out_cap) }
}

/// The exact prediction. Returns the number of values, `0` until known.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_predicted(
    ptr: *const ClientState,
    out_ptr: *mut f32,
    out_cap: i32,
) -> i32 {
    match unsafe { ptr.as_ref() }.and_then(|st| st.predicted()) {
        Some(values) => unsafe { write_values(values, out_ptr, out_cap) },
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_set_predicted(
    ptr: *mut ClientState,
    values_ptr: *const f32,
    count: i32,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.set_predicted(unsafe { read_values(values_ptr, count) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_correct_prediction(
    ptr: *mut ClientState,
    values_ptr: *const f32,
    count: i32,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.correct_prediction(unsafe { read_values(values_ptr, count) });
    }
}

/// What to draw after `dt` more seconds, corrections fading at `rate` per second.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_prediction_view(
    ptr: *mut ClientState,
    dt: f32,
    rate: f32,
    out_ptr: *mut f32,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let mut values = Vec::new();
    if !st.prediction_view(dt, rate, &mut values) {
        return 0;
    }
    unsafe { write_values(&values, out_ptr, out_cap) }
}

/// `cyg_client_prediction_view`, drawn `part` (`0` to `1`) of a client tick after
/// the last command, between the prediction before it and after it.
///
/// # Safety
/// `ptr` must come from `cyg_client_new` and `out_ptr` hold `out_cap` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_prediction_view_between(
    ptr: *mut ClientState,
    dt: f32,
    rate: f32,
    part: f32,
    out_ptr: *mut f32,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let mut values = Vec::new();
    if !st.prediction_view_between(dt, rate, part, &mut values) {
        return 0;
    }
    unsafe { write_values(&values, out_ptr, out_cap) }
}

/// Register an optimistic local spawn and return its stable `local_id` (`0` on null pointer).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_predict(
    ptr: *mut ClientState,
    kind: u16,
    token: u64,
    x: f32,
    y: f32,
    z: f32,
    vx: f32,
    vy: f32,
    vz: f32,
) -> u32 {
    let st = ffi_mut!(ptr, 0);
    st.spawn_predict(kind, token, [x, y, z], [vx, vy, vz])
}

/// Correlate an incoming server entity with the oldest pending local spawn (`kind < 0` matches any kind).
/// Pass `server_born_ms < 0.0` if unknown. Returns `local_id` or `0` if none matched.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_confirm_fifo(
    ptr: *mut ClientState,
    kind: i32,
    server_entity_id: i32,
    server_born_ms: f64,
) -> u32 {
    let st = ffi_mut!(ptr, 0);
    let k = (kind >= 0).then_some(kind as u16);
    let born = (server_born_ms >= 0.0).then_some(server_born_ms);
    st.confirm_spawn_fifo(k, server_entity_id, born).unwrap_or(0)
}

/// Correlate an incoming server entity with a pending local spawn by `token`.
/// Pass `server_born_ms < 0.0` if unknown. Returns `local_id` or `0` if none matched.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_confirm_token(
    ptr: *mut ClientState,
    token: u64,
    server_entity_id: i32,
    server_born_ms: f64,
) -> u32 {
    let st = ffi_mut!(ptr, 0);
    let born = (server_born_ms >= 0.0).then_some(server_born_ms);
    st.confirm_spawn_token(token, server_entity_id, born)
        .unwrap_or(0)
}

/// Advance unconfirmed local spawns by `dt_sec` and prune expired mispredicts at `now_ms`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_tick(
    ptr: *mut ClientState,
    now_ms: f64,
    dt_sec: f32,
) {
    ffi_mut!(ptr).tick_spawns(now_ms, dt_sec);
}

/// Copy `[x, y, z]` of a spawn entry into `out_xyz`. Returns `1` if found, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_pos(
    ptr: *const ClientState,
    local_id: u32,
    out_xyz: *mut f32,
) -> i32 {
    let st = ffi_ref!(ptr, 0);
    let Some(entry) = st.spawn_entry(local_id) else {
        return 0;
    };
    if !out_xyz.is_null() {
        let arr = entry.pos.to_array();
        unsafe { std::ptr::copy_nonoverlapping(arr.as_ptr(), out_xyz, 3) };
    }
    1
}

/// Return the correlated `server_entity_id` for `local_id`, or `-1` if still pending/missing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_server_id(
    ptr: *const ClientState,
    local_id: u32,
) -> i32 {
    unsafe { ptr.as_ref() }
        .and_then(|st| st.spawn_entry(local_id))
        .and_then(|e| e.server_entity_id)
        .unwrap_or(-1)
}

/// Total active predicted/correlated spawn entries.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_spawn_count(ptr: *const ClientState) -> i32 {
    unsafe { ptr.as_ref() }.map_or(0, |st| st.spawn_count() as i32)
}

/// Predict an optimistic event (`sim_born != 0` uses command grace ticks; `0` uses wall-clock TTL).
/// Returns `1` if newly predicted (replay-safe deduplication), `0` if already pending or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_predict(
    ptr: *mut ClientState,
    channel_id: u32,
    key: u64,
    sim_born: i32,
    grace_ticks: u32,
) -> i32 {
    i32::from(ffi_mut!(ptr, 0).predict_event(channel_id, key, sim_born != 0, grace_ticks))
}

/// Confirm a pending predicted event by `(channel_id, key)`. Returns `1` if found, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_confirm(
    ptr: *mut ClientState,
    channel_id: u32,
    key: u64,
) -> i32 {
    i32::from(ffi_mut!(ptr, 0).confirm_predicted_event(channel_id, key))
}

/// Confirm the oldest pending predicted event in `channel_id`. Returns `1` if found, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_confirm_channel(
    ptr: *mut ClientState,
    channel_id: u32,
) -> i32 {
    i32::from(ffi_mut!(ptr, 0).confirm_predicted_channel(channel_id).is_some())
}

/// Explicitly reject a pending predicted event. Returns `1` if found, `0` otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_reject(
    ptr: *mut ClientState,
    channel_id: u32,
    key: u64,
) -> i32 {
    i32::from(ffi_mut!(ptr, 0).reject_predicted_event(channel_id, key))
}

/// Expire UI-born predicted events whose wall-clock TTL has elapsed at `now_ms`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_tick(ptr: *mut ClientState, now_ms: f64) {
    ffi_mut!(ptr).tick_predicted_events(now_ms);
}

/// Check if `(channel_id, key)` is currently pending (`1` = pending, `0` = not pending).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_event_has(
    ptr: *const ClientState,
    channel_id: u32,
    key: u64,
) -> i32 {
    unsafe { ptr.as_ref() }.map_or(0, |st| i32::from(st.has_predicted_event(channel_id, key)))
}

/// Classify current prediction drift (`0` = Matched, `1` = Jitter, `2` = Diverging).
/// Pass `tolerance <= 0.0` to use the default `1e-3` float-noise floor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_drift_status(ptr: *const ClientState, tolerance: f32) -> i32 {
    let st = ffi_ref!(ptr, 0);
    let tol = (tolerance > 0.0).then_some(tolerance);
    st.drift_status(tol) as i32
}

/// Read rolling drift `(ema, peak)` metrics. Returns `1` on valid pointer, `0` on null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_drift_metrics(
    ptr: *const ClientState,
    out_ema: *mut f32,
    out_peak: *mut f32,
) -> i32 {
    let st = ffi_ref!(ptr, 0);
    let d = st.drift();
    if !out_ema.is_null() {
        unsafe { *out_ema = d.ema };
    }
    if !out_peak.is_null() {
        unsafe { *out_peak = d.peak };
    }
    1
}

/// Bind `(entity_id, field_name)` to the composite `SimReconciler`. Returns `1` if bound, `0` if full/invalid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_bind(
    ptr: *mut ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    angle_turn: f32,
    snap: f32,
) -> i32 {
    let st = ffi_mut!(ptr, 0);
    let Ok(name) = std::str::from_utf8(unsafe { read_slice(name_ptr, name_len) }) else {
        return 0;
    };
    let blend = if angle_turn > 0.0 {
        Blend::Angle { turn: angle_turn }
    } else {
        Blend::Linear
    };
    i32::from(st.sim_bind(entity_id, name, FieldRule { blend, snap }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_clear(ptr: *mut ClientState) {
    ffi_mut!(ptr).sim_clear();
}

/// Authoritative composite pose values from the server and their revision. Returns count (`0` until known).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_server(
    ptr: *const ClientState,
    out_ptr: *mut f32,
    out_cap: i32,
    out_revision: *mut u32,
) -> i32 {
    let st = ffi_ref!(ptr, 0);
    let Some((values, rev)) = st.sim_server() else {
        return 0;
    };
    if !out_revision.is_null() {
        unsafe { *out_revision = rev };
    }
    unsafe { write_values(values, out_ptr, out_cap) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_correct(
    ptr: *mut ClientState,
    values_ptr: *const f32,
    count: i32,
) {
    ffi_mut!(ptr).sim_correct(unsafe { read_values(values_ptr, count) });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_advance(
    ptr: *mut ClientState,
    values_ptr: *const f32,
    count: i32,
) {
    ffi_mut!(ptr).sim_advance(unsafe { read_values(values_ptr, count) });
}

/// Render pose of the composite `SimReconciler` after `dt` seconds, decaying offsets at `rate`/sec.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sim_view(
    ptr: *mut ClientState,
    dt: f32,
    rate: f32,
    out_ptr: *mut f32,
    out_cap: i32,
) -> i32 {
    let st = ffi_mut!(ptr, 0);
    let mut out = Vec::new();
    if !st.sim_view(dt, rate, &mut out) {
        return 0;
    }
    unsafe { write_values(&out, out_ptr, out_cap) }
}
