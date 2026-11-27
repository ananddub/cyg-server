//! Interpolated reading of the synced state (see the `interpolation` module).

use super::{ffi_ref, read_slice};
use crate::core::ClientState;
use crate::interpolation::{Blend, FieldRule};

unsafe fn read_name<'a>(ptr: *const u8, len: i32) -> Option<&'a str> {
    std::str::from_utf8(unsafe { read_slice(ptr, len) }).ok()
}

/// Smooth every numeric field called `name`. `angle_turn` is the size of a full
/// turn for an angle (360 for degrees), or `0` for a plain number; a change
/// above `snap` is shown at once, `0` for no limit. Returns `1` on success.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_interpolate(
    ptr: *mut ClientState,
    name_ptr: *const u8,
    name_len: i32,
    angle_turn: f32,
    snap: f32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let Some(name) = (unsafe { read_name(name_ptr, name_len) }) else {
        return 0;
    };
    let blend = if angle_turn > 0.0 {
        Blend::Angle { turn: angle_turn }
    } else {
        Blend::Linear
    };
    st.interpolate(name, FieldRule { blend, snap });
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_set_interpolation(
    ptr: *mut ClientState,
    delay_ms: f64,
    max_extrapolation_ms: f64,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.set_interpolation(delay_ms, max_extrapolation_ms);
    }
}

/// With `curved` not `0`, smoothed values follow curves between updates instead
/// of straight lines.
///
/// # Safety
/// `ptr` must come from `cyg_client_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_set_interpolation_curve(ptr: *mut ClientState, curved: i32) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.set_curved_interpolation(curved != 0);
    }
}

/// The server time to draw at local time `now_ms`, or `-1` if not yet known.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_render_time(ptr: *mut ClientState, now_ms: f64) -> f64 {
    unsafe { ptr.as_mut() }
        .and_then(|st| st.render_time(now_ms))
        .unwrap_or(-1.0)
}

/// [`cyg_client_render_time`] for now, on the clock of `cyg_client_poll`.
#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_render_time_now(ptr: *mut ClientState) -> f64 {
    unsafe { ptr.as_mut() }
        .and_then(|st| st.render_time_now())
        .unwrap_or(-1.0)
}

/// A numeric field at server time `time_ms`. Returns `1` and writes `out_value`,
/// or `0` if the entity has no such number.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_sample(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    time_ms: f64,
    out_value: *mut f32,
) -> i32 {
    let Some(value) = unsafe { ptr.as_ref() }.and_then(|st| {
        let name = unsafe { read_name(name_ptr, name_len) }?;
        st.sample_f32(entity_id, name, time_ms)
    }) else {
        return 0;
    };
    if !out_value.is_null() {
        unsafe { *out_value = value };
    }
    1
}

/// Dead-reckon a numeric field forward up to `max_extrap_ms` when `time` is ahead of
/// the newest server sample. Returns `NaN` if the entity or field is not present.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_reckon_f32(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    time: f64,
    max_extrap_ms: f64,
) -> f32 {
    let st = ffi_ref!(ptr, f32::NAN);
    let Some(name) = (unsafe { read_name(name_ptr, name_len) }) else {
        return f32::NAN;
    };
    st.reckon_f32(entity_id, name, time, max_extrap_ms)
        .unwrap_or(f32::NAN)
}
