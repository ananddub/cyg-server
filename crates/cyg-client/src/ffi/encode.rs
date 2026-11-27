//! Outgoing frames.

use super::{read_slice, write_out};
use crate::core::ClientState;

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

/// Encode a latency probe into `out_ptr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_encode_ping(
    ptr: *mut ClientState,
    nonce: u32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return -1;
    };
    let encoded = st.encode_ping(nonce);
    unsafe { write_out(out_ptr, out_cap, &encoded) }
}
