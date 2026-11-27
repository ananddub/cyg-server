//! The server's clock and when the state is from (see the `clock` module). Local
//! times are milliseconds from any monotonic clock.

use super::write_out;
use crate::core::ClientState;

/// Bytes of a clock ping frame.
const CLOCK_PING_BYTES: i32 = 12;

/// Report the local time before `cyg_client_feed_packet`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_set_time(ptr: *mut ClientState, now_ms: f64) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.set_time(now_ms);
    }
}

/// Write a clock ping into `out_ptr` if one is due. Returns its length, `0` if
/// none is due, or `-length` if the buffer is too small.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_clock_ping(
    ptr: *mut ClientState,
    now_ms: f64,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    if out_ptr.is_null() || out_cap < CLOCK_PING_BYTES {
        return -CLOCK_PING_BYTES;
    }
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    match st.clock_ping(now_ms) {
        Some(frame) => unsafe { write_out(out_ptr, out_cap, &frame) },
        None => 0,
    }
}

/// The server's clock at local time `now_ms`, or `-1` if not yet known.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_server_time(ptr: *mut ClientState, now_ms: f64) -> f64 {
    unsafe { ptr.as_mut() }
        .and_then(|st| st.server_time(now_ms))
        .unwrap_or(-1.0)
}

/// The server's clock now, on the clock of `cyg_client_poll`; `-1` if unknown.
#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_server_time_now(ptr: *mut ClientState) -> f64 {
    unsafe { ptr.as_mut() }
        .and_then(|st| st.server_time_now())
        .unwrap_or(-1.0)
}

/// The round trip behind the clock estimate, or `-1` if not yet known.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_clock_round_trip(ptr: *const ClientState) -> f64 {
    unsafe { ptr.as_ref() }
        .and_then(|st| st.clock_round_trip())
        .unwrap_or(-1.0)
}

/// Server tick and time of the newest synced state; `0` if none carried them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_state_time(
    ptr: *const ClientState,
    out_tick: *mut u32,
    out_server_ms: *mut f64,
) -> i32 {
    let Some((tick, server_ms)) = unsafe { ptr.as_ref() }.and_then(|st| st.state_time()) else {
        return 0;
    };
    if !out_tick.is_null() {
        unsafe { *out_tick = tick };
    }
    if !out_server_ms.is_null() {
        unsafe { *out_server_ms = server_ms };
    }
    1
}
