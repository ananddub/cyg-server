//! Change batches and resynchronising.

use super::write_out;
use crate::core::ClientState;

/// Discard all synced state before receiving it again over a new connection; the
/// change batches then report only what differs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_begin_resync(ptr: *mut ClientState) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.begin_resync();
    }
}

/// Start recording state changes for `cyg_client_take_changes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_track_changes(ptr: *mut ClientState) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.track_changes();
    }
}

/// Copy the next change batch (format: see the `changes` module) into `out_ptr`.
/// Returns its length, `0` if there is nothing new, or `-length` if the buffer is
/// too small, in which case the batch is kept for the next call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_take_changes(
    ptr: *mut ClientState,
    out_ptr: *mut u8,
    out_cap: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let Some(batch) = st.unsent_changes.take().or_else(|| st.take_changes()) else {
        return 0;
    };
    let written = unsafe { write_out(out_ptr, out_cap, &batch) };
    if written < 0 {
        st.unsent_changes = Some(batch);
    }
    written
}
