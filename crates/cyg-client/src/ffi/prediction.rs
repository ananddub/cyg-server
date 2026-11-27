//! Prediction and interpolation.

use crate::core::ClientState;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_predict_input(
    ptr: *mut ClientState,
    seq: u32,
    dx: f32,
    dy: f32,
    dz: f32,
    dt: f32,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.prediction.push_and_predict(seq, dx, dy, dz, dt);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_reconcile(
    ptr: *mut ClientState,
    ack_seq: u32,
    server_x: f32,
    server_y: f32,
    server_z: f32,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.prediction
            .reconcile(ack_seq, server_x, server_y, server_z);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_step_visual(
    ptr: *mut ClientState,
    dt: f32,
    decay_rate: f32,
    out_xyz: *mut f32,
) {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return;
    };
    st.prediction.smooth_visual(dt, decay_rate);
    if !out_xyz.is_null() {
        unsafe {
            *out_xyz.add(0) = st.prediction.visual[0];
            *out_xyz.add(1) = st.prediction.visual[1];
            *out_xyz.add(2) = st.prediction.visual[2];
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_interp_push(
    ptr: *mut ClientState,
    entity_id: i32,
    server_ms: u32,
    x: f32,
    y: f32,
    z: f32,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.interp.push_snapshot(entity_id, server_ms, x, y, z);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_interp_sample(
    ptr: *const ClientState,
    entity_id: i32,
    render_ms: f32,
    out_xyz: *mut f32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    let Some(pos) = st.interp.sample(entity_id, render_ms) else {
        return 0;
    };
    if !out_xyz.is_null() {
        unsafe {
            *out_xyz.add(0) = pos[0];
            *out_xyz.add(1) = pos[1];
            *out_xyz.add(2) = pos[2];
        }
    }
    1
}
