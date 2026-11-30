//! Numbered player commands (see `ClientState::command`).

use super::{ffi_mut, ffi_out, ffi_ref, ffi_require_buf, read_slice};
use crate::core::ClientState;

/// Room a command frame may need: header, up to eight repeated commands.
const COMMAND_FRAME_BYTES: i32 = 8 + 5 + 8 * 129;

/// Add the next command and write the frame to send. Returns its length, `0` if
/// the command is too long, or `-length` if the buffer is too small (nothing is
/// recorded then).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_command(
    ptr: *mut ClientState,
    data_ptr: *const u8,
    data_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    ffi_require_buf!(out_ptr, out_cap, COMMAND_FRAME_BYTES);
    let st = ffi_mut!(ptr, 0);
    ffi_out!(out_ptr, out_cap, st.command(unsafe { read_slice(data_ptr, data_len) }), none = 0)
}

/// The latest commands again, if they are overdue for an acknowledgement; call
/// it regularly with a local clock and send what it writes. Returns the frame's
/// length, `0` if nothing is due, or `-length` if the buffer is too small.
/// Hosts using `cyg_client_poll` need not.
///
/// # Safety
/// `ptr` must come from `cyg_client_new` and `out_ptr` hold `out_cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_resend_commands(
    ptr: *mut ClientState,
    now_ms: f64,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    ffi_require_buf!(out_ptr, out_cap, COMMAND_FRAME_BYTES);
    let st = ffi_mut!(ptr, 0);
    ffi_out!(out_ptr, out_cap, st.resend_commands(now_ms), none = 0)
}

/// The server's ticks a second, told when the seat was given; `0` if unknown.
///
/// # Safety
/// `ptr` must come from `cyg_client_new` or be null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_tick_rate(ptr: *const ClientState) -> u32 {
    ffi_ref!(ptr, 0).tick_rate().map_or(0, u32::from)
}

/// Add the next command and send it; returns its number, `0` if it was not sent.
#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_send_command(
    ptr: *mut ClientState,
    data_ptr: *const u8,
    data_len: i32,
) -> u32 {
    let st = ffi_mut!(ptr, 0);
    st.send_command_net(unsafe { read_slice(data_ptr, data_len) })
        .unwrap_or(0)
}

/// How many commands each frame repeats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_set_command_redundancy(ptr: *mut ClientState, count: u32) {
    ffi_mut!(ptr).set_command_redundancy(count as usize);
}

/// The number of the latest command.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_last_command(ptr: *const ClientState) -> u32 {
    unsafe { ptr.as_ref() }.map_or(0, ClientState::last_command)
}

/// The latest acknowledgement; `0` if none has arrived.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_command_ack(
    ptr: *const ClientState,
    out_number: *mut u32,
    out_tick: *mut u32,
) -> i32 {
    let Some((number, tick)) = unsafe { ptr.as_ref() }.and_then(|st| st.command_ack()) else {
        return 0;
    };
    if !out_number.is_null() {
        unsafe { *out_number = number };
    }
    if !out_tick.is_null() {
        unsafe { *out_tick = tick };
    }
    1
}

/// How many commands await acknowledgement.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_pending_command_count(ptr: *const ClientState) -> i32 {
    unsafe { ptr.as_ref() }.map_or(0, |st| st.pending_commands().len() as i32)
}

/// The unacknowledged command at `index`, oldest first. Returns its length and
/// writes `out_number`, `-length` if the buffer is too small, or `-1000` if there
/// is no such command.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_pending_command(
    ptr: *const ClientState,
    index: i32,
    out_number: *mut u32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let command = unsafe { ptr.as_ref() }
        .zip(usize::try_from(index).ok())
        .and_then(|(st, index)| st.pending_commands().nth(index));
    let Some((number, data)) = command else {
        return -1000;
    };
    if !out_number.is_null() {
        unsafe { *out_number = number };
    }
    ffi_out!(out_ptr, out_cap, data)
}

/// [`cyg_client_command`] with a client-only `ctx` sidecar kept with the command
/// until it is acknowledged (never sent). `0` too if `ctx` is over 4 KiB.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_command_ctx(
    ptr: *mut ClientState,
    data_ptr: *const u8,
    data_len: i32,
    ctx_ptr: *const u8,
    ctx_len: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    ffi_require_buf!(out_ptr, out_cap, COMMAND_FRAME_BYTES);
    let st = ffi_mut!(ptr, 0);
    let (data, ctx) = unsafe { (read_slice(data_ptr, data_len), read_slice(ctx_ptr, ctx_len)) };
    ffi_out!(out_ptr, out_cap, st.command_with_ctx(data, ctx), none = 0)
}

/// The `ctx` of the unacknowledged command at `index`. Returns its length,
/// `-length` if the buffer is too small, or `-1000` if there is no such command.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_pending_command_ctx(
    ptr: *const ClientState,
    index: i32,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let command = unsafe { ptr.as_ref() }
        .zip(usize::try_from(index).ok())
        .and_then(|(st, index)| st.pending_commands_ctx().nth(index));
    let Some((_, _, ctx)) = command else {
        return -1000;
    };
    ffi_out!(out_ptr, out_cap, ctx)
}
