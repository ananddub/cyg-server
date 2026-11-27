//! The native UDP connection.

use super::read_slice;
use crate::core::ClientState;
use crate::session::{Heartbeat, ReconnectPolicy};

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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_disconnect(ptr: *mut ClientState) {
    if let Some(st) = unsafe { ptr.as_mut() } {
        st.disconnect();
    }
}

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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_poll(ptr: *mut ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    st.poll_net() as i32
}

/// Send the join handshake with a matchmaking seat token over the connected UDP socket.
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

/// Leave the room on purpose over the connected UDP socket.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_leave(ptr: *mut ClientState) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    i32::from(st.leave_net())
}

/// Join a room over UDP with a matchmaking seat token and keep the seat:
/// `cyg_client_poll` then pings, reconnects and reports `EVENT_*` connection
/// events. A heartbeat value of `0` selects the default. Returns `1` if the
/// attempt started.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_join_udp(
    ptr: *mut ClientState,
    addr_ptr: *const u8,
    addr_len: i32,
    token_ptr: *const u8,
    token_len: i32,
    reconnect: i32,
    max_retries: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
    ping_interval_ms: u32,
    ping_timeout_ms: u32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let (Ok(addr), Ok(token)) = (
        std::str::from_utf8(unsafe { read_slice(addr_ptr, addr_len) }),
        std::str::from_utf8(unsafe { read_slice(token_ptr, token_len) }),
    ) else {
        return 0;
    };
    let policy = policy(reconnect, max_retries, min_delay_ms, max_delay_ms);
    let heartbeat = heartbeat(ping_interval_ms, ping_timeout_ms);
    i32::from(st.join_udp(addr, token, policy, heartbeat).is_ok())
}

/// `cyg_client_join_udp`, encrypted: pass the reservation's `udpCredential`,
/// fetched over HTTPS, instead of the seat token.
///
/// # Safety
/// `ptr` must come from `cyg_client_new`; each pointer must have its length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_join_udp_secure(
    ptr: *mut ClientState,
    addr_ptr: *const u8,
    addr_len: i32,
    credential_ptr: *const u8,
    credential_len: i32,
    reconnect: i32,
    max_retries: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
    ping_interval_ms: u32,
    ping_timeout_ms: u32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let (Ok(addr), Ok(credential)) = (
        std::str::from_utf8(unsafe { read_slice(addr_ptr, addr_len) }),
        std::str::from_utf8(unsafe { read_slice(credential_ptr, credential_len) }),
    ) else {
        return 0;
    };
    let policy = policy(reconnect, max_retries, min_delay_ms, max_delay_ms);
    let heartbeat = heartbeat(ping_interval_ms, ping_timeout_ms);
    i32::from(
        st.join_udp_secure(addr, credential, policy, heartbeat)
            .is_ok(),
    )
}

/// Like `cyg_client_join_udp` over a WebSocket: `url` is a `ws://` seat address
/// with its token (see `cyg_client_seat_url`). Returns `1` if the attempt
/// started, without waiting for the connection.
#[cfg(feature = "ws")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_join_ws(
    ptr: *mut ClientState,
    url_ptr: *const u8,
    url_len: i32,
    reconnect: i32,
    max_retries: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
    ping_interval_ms: u32,
    ping_timeout_ms: u32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    let Ok(url) = std::str::from_utf8(unsafe { read_slice(url_ptr, url_len) }) else {
        return 0;
    };
    let policy = policy(reconnect, max_retries, min_delay_ms, max_delay_ms);
    let heartbeat = heartbeat(ping_interval_ms, ping_timeout_ms);
    i32::from(st.join_ws(url, policy, heartbeat).is_ok())
}

/// Also accept `wss://` servers certified by the PEM certificates given, such as
/// a self-signed one. Returns `0` if there is no usable certificate.
///
/// # Safety
/// `ptr` must come from `cyg_client_new` and `pem_ptr` point to `pem_len` bytes.
#[cfg(feature = "tls")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyg_client_trust_certificate(
    ptr: *mut ClientState,
    pem_ptr: *const u8,
    pem_len: i32,
) -> i32 {
    let Some(st) = (unsafe { ptr.as_mut() }) else {
        return 0;
    };
    i32::from(st.trust_certificate(unsafe { read_slice(pem_ptr, pem_len) }))
}

fn policy(
    reconnect: i32,
    max_retries: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
) -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: reconnect != 0,
        max_retries,
        min_delay_ms,
        max_delay_ms,
    }
}

/// A value of `0` selects the default.
fn heartbeat(interval_ms: u32, timeout_ms: u32) -> Heartbeat {
    let default = Heartbeat::default();
    let or = |value: u32, fallback| if value == 0 { fallback } else { value };
    Heartbeat {
        interval_ms: or(interval_ms, default.interval_ms),
        timeout_ms: or(timeout_ms, default.timeout_ms),
    }
}
