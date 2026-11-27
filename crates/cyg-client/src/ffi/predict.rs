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

use super::read_slice;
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
