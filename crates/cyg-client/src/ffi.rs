//! C-ABI (`extern "C"`) exports for Godot, Unity, Unreal, C/C++, and WebAssembly.

use std::slice;

use crate::core::{ClientEvent, ClientState};

pub const EVENT_NONE: i32 = 0;
pub const EVENT_SCHEMA_READY: i32 = 1;
pub const EVENT_STATE_UPDATED: i32 = 2;
pub const EVENT_ENTITY_REMOVED: i32 = 3;
pub const EVENT_MESSAGE: i32 = 4;
pub const EVENT_TIMED: i32 = 5;
pub const EVENT_VOICE: i32 = 6;
/// An output buffer is too small. The event stays queued and the length
/// out-parameters hold the negated sizes required.
pub const EVENT_BUFFER_TOO_SMALL: i32 = -2;

#[unsafe(no_mangle)]
pub extern "C" fn cyg_client_alloc(len: i32) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(0) as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_dealloc(ptr: *mut u8, len: i32) {
    if !ptr.is_null() && len > 0 {
        unsafe { drop(Vec::from_raw_parts(ptr, 0, len as usize)) };
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cyg_client_new() -> *mut ClientState {
    Box::into_raw(Box::new(ClientState::new()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_free(ptr: *mut ClientState) {
    if !ptr.is_null() {
        unsafe { drop(Box::from_raw(ptr)) };
    }
}

unsafe fn read_slice<'a>(ptr: *const u8, len: i32) -> &'a [u8] {
    if ptr.is_null() || len <= 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(ptr, len as usize) }
    }
}

unsafe fn write_out(dst: *mut u8, cap: i32, src: &[u8]) -> i32 {
    if dst.is_null() || cap < src.len() as i32 {
        return -(src.len() as i32);
    }
    if !src.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len()) };
    }
    src.len() as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_encode_input(
    ptr: *mut ClientState,
    reliable: i32,
    tick: u32,
    in_ptr: *const u8,
    in_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return -1;
    };
    let payload = unsafe { read_slice(in_ptr, in_len) };
    let encoded = st.encode_input(reliable != 0, tick, payload);
    unsafe { write_out(out_ptr, out_cap, &encoded) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_encode_msg(
    ptr: *mut ClientState,
    kind_ptr: *const u8,
    kind_len: i32,
    in_ptr: *const u8,
    in_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return -1;
    };
    let kind_bytes = unsafe { read_slice(kind_ptr, kind_len) };
    let kind = std::str::from_utf8(kind_bytes).unwrap_or("");
    let payload = unsafe { read_slice(in_ptr, in_len) };
    let encoded = st.encode_message(kind, payload);
    unsafe { write_out(out_ptr, out_cap, &encoded) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_feed_packet(
    ptr: *mut ClientState,
    in_ptr: *const u8,
    in_len: i32,
) {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return;
    };
    let raw = unsafe { read_slice(in_ptr, in_len) };
    st.feed_packet(raw);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_pending_events(ptr: *const ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    st.pending_events() as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_pop_event(
    ptr: *mut ClientState,
    out_a: *mut u32,
    out_b: *mut u32,
    out_name_ptr: *mut u8,
    out_name_cap: i32,
    out_name_len: *mut i32,
    out_data_ptr: *mut u8,
    out_data_cap: i32,
    out_data_len: *mut i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return EVENT_NONE;
    };
    let (name_need, data_need) = match st.peek_event() {
        None => return EVENT_NONE,
        Some(ClientEvent::Message { kind, payload }) => (kind.len(), payload.len()),
        Some(ClientEvent::Timed { payload, .. }) => (0, payload.len()),
        Some(ClientEvent::Voice {
            speaker, payload, ..
        }) => (speaker.len(), payload.len()),
        Some(_) => (0, 0),
    };
    // A null pointer means the caller does not want that part.
    let too_small = |ptr: *mut u8, cap: i32, need: usize| {
        !ptr.is_null() && (cap.max(0) as usize) < need
    };
    if too_small(out_name_ptr, out_name_cap, name_need)
        || too_small(out_data_ptr, out_data_cap, data_need)
    {
        if !out_name_len.is_null() {
            unsafe { *out_name_len = -(name_need as i32) };
        }
        if !out_data_len.is_null() {
            unsafe { *out_data_len = -(data_need as i32) };
        }
        return EVENT_BUFFER_TOO_SMALL;
    }
    let Some(ev) = st.pop_event() else {
        return EVENT_NONE;
    };
    match ev {
        ClientEvent::SchemaReady => EVENT_SCHEMA_READY,
        ClientEvent::StateUpdated => EVENT_STATE_UPDATED,
        ClientEvent::EntityRemoved(eid) => {
            if !out_a.is_null() {
                unsafe { *out_a = eid as u32 };
            }
            EVENT_ENTITY_REMOVED
        }
        ClientEvent::Message { kind, payload } => {
            let n_res = unsafe { write_out(out_name_ptr, out_name_cap, kind.as_bytes()) };
            if !out_name_len.is_null() {
                unsafe { *out_name_len = n_res };
            }
            let d_res = unsafe { write_out(out_data_ptr, out_data_cap, &payload) };
            if !out_data_len.is_null() {
                unsafe { *out_data_len = d_res };
            }
            EVENT_MESSAGE
        }
        ClientEvent::Timed {
            server_ms,
            input_seq,
            payload,
        } => {
            if !out_a.is_null() {
                unsafe { *out_a = server_ms };
            }
            if !out_b.is_null() {
                unsafe { *out_b = input_seq };
            }
            let d_res = unsafe { write_out(out_data_ptr, out_data_cap, &payload) };
            if !out_data_len.is_null() {
                unsafe { *out_data_len = d_res };
            }
            EVENT_TIMED
        }
        ClientEvent::Voice {
            speaker,
            gain,
            payload,
        } => {
            if !out_a.is_null() {
                unsafe { *out_a = gain.to_bits() };
            }
            let n_res = unsafe { write_out(out_name_ptr, out_name_cap, speaker.as_bytes()) };
            if !out_name_len.is_null() {
                unsafe { *out_name_len = n_res };
            }
            let d_res = unsafe { write_out(out_data_ptr, out_data_cap, &payload) };
            if !out_data_len.is_null() {
                unsafe { *out_data_len = d_res };
            }
            EVENT_VOICE
        }
    }
}

unsafe fn lookup_field<'a>(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
) -> Option<&'a crate::core::EntityValue> {
    let st = unsafe { ptr.as_ref() }?;
    let name = std::str::from_utf8(unsafe { read_slice(name_ptr, name_len) }).ok()?;
    st.get_field(entity_id, name)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_f32(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut f32,
) -> i32 {
    if let Some(crate::core::EntityValue::F32(v)) =
        unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) }
    {
        if !out_val.is_null() {
            unsafe { *out_val = *v };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_i32(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut i32,
) -> i32 {
    if let Some(crate::core::EntityValue::I32(v)) =
        unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) }
    {
        if !out_val.is_null() {
            unsafe { *out_val = *v };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_bool(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_val: *mut i32,
) -> i32 {
    if let Some(crate::core::EntityValue::Bool(v)) =
        unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) }
    {
        if !out_val.is_null() {
            unsafe { *out_val = i32::from(*v) };
        }
        1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_get_str(
    ptr: *const ClientState,
    entity_id: i32,
    name_ptr: *const u8,
    name_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(crate::core::EntityValue::Str(s)) =
        (unsafe { lookup_field(ptr, entity_id, name_ptr, name_len) })
    else {
        return -1;
    };
    unsafe { write_out(out_ptr, out_cap, s.as_bytes()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_entity_ids(
    ptr: *const ClientState,
    out_ptr: *mut i32,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    let ids = st.entity_ids();
    if out_ptr.is_null() || out_cap <= 0 {
        return ids.len() as i32;
    }
    let count = ids.len().min(out_cap as usize);
    unsafe { std::ptr::copy_nonoverlapping(ids.as_ptr(), out_ptr, count) };
    count as i32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_schema_desc(
    ptr: *const ClientState,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return -1;
    };
    let mut parts: Vec<String> = st
        .schema_fields()
        .into_iter()
        .map(|(id, kind, name)| format!("{id}:{kind}:{name}"))
        .collect();
    parts.sort();
    let s = parts.join(",");
    unsafe { write_out(out_ptr, out_cap, s.as_bytes()) }
}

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
        st.prediction.reconcile(ack_seq, server_x, server_y, server_z);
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

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_connect_udp(
    ptr: *mut ClientState,
    addr_ptr: *const u8,
    addr_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let Ok(addr) = std::str::from_utf8(unsafe { read_slice(addr_ptr, addr_len) }) else {
        return 0;
    };
    i32::from(st.connect_udp(addr).is_ok())
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_disconnect(ptr: *mut ClientState) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.disconnect();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_send_input(
    ptr: *mut ClientState,
    reliable: i32,
    tick: u32,
    in_ptr: *const u8,
    in_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let payload = unsafe { read_slice(in_ptr, in_len) };
    i32::from(st.send_input_net(reliable != 0, tick, payload))
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_send_msg(
    ptr: *mut ClientState,
    kind_ptr: *const u8,
    kind_len: i32,
    in_ptr: *const u8,
    in_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let kind = std::str::from_utf8(unsafe { read_slice(kind_ptr, kind_len) }).unwrap_or("");
    let payload = unsafe { read_slice(in_ptr, in_len) };
    i32::from(st.send_msg_net(kind, payload))
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_poll(ptr: *mut ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    st.poll_net() as i32
}

/// Send the join handshake with a matchmaking seat token over the connected UDP socket.
#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_join(
    ptr: *mut ClientState,
    token_ptr: *const u8,
    token_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let Ok(token) = std::str::from_utf8(unsafe { read_slice(token_ptr, token_len) }) else {
        return 0;
    };
    i32::from(st.join_net(token))
}

/// `1` while every reliable packet is deliverable, `0` once the link is broken.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_link_ok(ptr: *const ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    i32::from(!st.link.is_broken())
}
