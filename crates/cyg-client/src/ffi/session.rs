//! Joining, reconnecting and leaving (see the `session` module). Times are
//! milliseconds from any monotonic clock.

use super::{read_slice, write_out};
use crate::core::ClientState;
use crate::session::{Action, ReconnectPolicy};

pub const ACTION_NONE: i32 = 0;
pub const ACTION_OPEN: i32 = 1;
pub const ACTION_ABANDON: i32 = 2;
/// `out_a` is `1` for a consented leave.
pub const ACTION_CLOSE: i32 = 3;
/// The output buffer receives the frame.
pub const ACTION_SEND: i32 = 4;
pub const ACTION_JOINED: i32 = 5;
pub const ACTION_RECONNECTED: i32 = 6;
/// `out_a` holds the close code, here and in the two actions below.
pub const ACTION_DROPPED: i32 = 7;
pub const ACTION_ATTEMPT_FAILED: i32 = 8;
pub const ACTION_LEFT: i32 = 9;
/// Only asked for when a heartbeat is set, which this interface does not do.
pub const ACTION_PING: i32 = 10;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_start(
    ptr: *mut ClientState,
    reconnect: i32,
    max_retries: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
    resumable: i32,
    now_ms: f64,
) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        let policy = ReconnectPolicy {
            enabled: reconnect != 0,
            max_retries,
            min_delay_ms,
            max_delay_ms,
        };
        st.session.start(policy, resumable != 0, now_ms as u64);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_closed(ptr: *mut ClientState, code: u32, now_ms: f64) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.session.closed(code, now_ms as u64);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_tick(ptr: *mut ClientState, now_ms: f64) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.session_tick(now_ms as u64);
    }
}

/// `1` if an attempt started, `0` if there is nothing to resume.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_reconnect(ptr: *mut ClientState, now_ms: f64) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    i32::from(st.session_reconnect(now_ms as u64))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_leave(ptr: *mut ClientState, consented: i32) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.session.leave(consented != 0);
    }
}

/// `1` while outgoing frames must go to `cyg_client_session_hold`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_holding(ptr: *const ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_ref() }) else {
        return 0;
    };
    i32::from(st.session.is_holding())
}

/// Keep a frame while reconnecting; `0` if it should be sent right away instead.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_hold(
    ptr: *mut ClientState,
    frame_ptr: *const u8,
    frame_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let frame = unsafe { read_slice(frame_ptr, frame_len) };
    i32::from(st.session.hold(frame))
}

/// When to call `cyg_client_session_tick`, or `-1` if there is nothing pending.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_deadline(ptr: *const ClientState) -> f64 {
    unsafe { ptr.as_ref() }
        .and_then(|st| st.session.deadline())
        .map_or(-1.0, |at| at as f64)
}

/// The next action, as an `ACTION_*` code. If the buffer is too small for a
/// frame, returns `-2`, stores the negated size in `out_len` and keeps the action.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_session_poll(
    ptr: *mut ClientState,
    out_a: *mut u32,
    out_ptr: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return ACTION_NONE;
    };
    let mut written = 0;
    if let Some(Action::Send(frame)) = st.session.peek_action() {
        written = unsafe { write_out(out_ptr, out_cap, frame) };
        if written < 0 {
            if !out_len.is_null() {
                unsafe { *out_len = written };
            }
            return super::EVENT_BUFFER_TOO_SMALL;
        }
    }
    let Some(action) = st.session.pop_action() else {
        return ACTION_NONE;
    };
    let (code, a) = match action {
        Action::Open => (ACTION_OPEN, 0),
        Action::Abandon => (ACTION_ABANDON, 0),
        Action::Close { consented } => (ACTION_CLOSE, u32::from(consented)),
        Action::Send(_) => (ACTION_SEND, 0),
        Action::Ping => (ACTION_PING, 0),
        Action::Joined => (ACTION_JOINED, 0),
        Action::Reconnected => (ACTION_RECONNECTED, 0),
        Action::Dropped { code } => (ACTION_DROPPED, code),
        Action::AttemptFailed { code } => (ACTION_ATTEMPT_FAILED, code),
        Action::Left { code } => (ACTION_LEFT, code),
    };
    if !out_a.is_null() {
        unsafe { *out_a = a };
    }
    if !out_len.is_null() {
        unsafe { *out_len = written };
    }
    code
}
