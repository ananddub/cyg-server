//! Feeding packets and draining events.

use super::{read_slice, write_out};
use crate::core::{ClientEvent, ClientState};

pub const EVENT_NONE: i32 = 0;
pub const EVENT_SCHEMA_READY: i32 = 1;
pub const EVENT_STATE_UPDATED: i32 = 2;
pub const EVENT_ENTITY_REMOVED: i32 = 3;
pub const EVENT_MESSAGE: i32 = 4;
pub const EVENT_TIMED: i32 = 5;
pub const EVENT_VOICE: i32 = 6;
pub const EVENT_SYNC_END: i32 = 7;
/// `out_a` holds this client's player id.
pub const EVENT_JOINED: i32 = 8;
/// `out_a` holds the ping nonce.
pub const EVENT_PONG: i32 = 9;
/// The native transport's connection events; `out_a` holds the close code.
pub const EVENT_DROPPED: i32 = 10;
pub const EVENT_RECONNECTED: i32 = 11;
pub const EVENT_ATTEMPT_FAILED: i32 = 12;
pub const EVENT_LEFT: i32 = 13;
/// `out_a` holds the command number, `out_b` the server tick.
pub const EVENT_COMMAND_ACK: i32 = 14;
/// An output buffer is too small. The event stays queued and the length
/// out-parameters hold the negated sizes required.
pub const EVENT_BUFFER_TOO_SMALL: i32 = -2;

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
    let too_small =
        |ptr: *mut u8, cap: i32, need: usize| !ptr.is_null() && (cap.max(0) as usize) < need;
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
        ClientEvent::SyncEnd => EVENT_SYNC_END,
        ClientEvent::Reconnected => EVENT_RECONNECTED,
        ClientEvent::CommandAck { number, tick } => {
            if !out_a.is_null() {
                unsafe { *out_a = number };
            }
            if !out_b.is_null() {
                unsafe { *out_b = tick };
            }
            EVENT_COMMAND_ACK
        }
        ClientEvent::Dropped { code } => {
            if !out_a.is_null() {
                unsafe { *out_a = code };
            }
            EVENT_DROPPED
        }
        ClientEvent::AttemptFailed { code } => {
            if !out_a.is_null() {
                unsafe { *out_a = code };
            }
            EVENT_ATTEMPT_FAILED
        }
        ClientEvent::Left { code } => {
            if !out_a.is_null() {
                unsafe { *out_a = code };
            }
            EVENT_LEFT
        }
        ClientEvent::Joined { player_id } => {
            if !out_a.is_null() {
                unsafe { *out_a = player_id as u32 };
            }
            EVENT_JOINED
        }
        ClientEvent::Pong { nonce } => {
            if !out_a.is_null() {
                unsafe { *out_a = nonce };
            }
            EVENT_PONG
        }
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
