//! Event delivery guarantees of the client core and its C ABI.

use crate::core::{ClientEvent, ClientState, TAG_MESSAGE};
use crate::ffi::*;

fn message(kind: &str, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![TAG_MESSAGE];
    packet.extend_from_slice(&(kind.len() as u16).to_le_bytes());
    packet.extend_from_slice(kind.as_bytes());
    packet.extend_from_slice(payload);
    packet
}

#[test]
fn events_are_not_lost_in_a_burst() {
    let mut client = ClientState::new();
    for i in 0..500u32 {
        client.feed_packet(&message("n", &i.to_le_bytes()));
    }
    assert_eq!(client.pending_events(), 500);
    assert_eq!(client.dropped_events(), 0);
    assert!(matches!(
        client.pop_event(),
        Some(ClientEvent::Message { payload, .. }) if payload == 0u32.to_le_bytes()
    ));
}

#[test]
fn ffi_keeps_the_event_when_a_buffer_is_too_small() {
    let ptr = cyg_client_new();
    let packet = message("chat", &[7u8; 300]);
    unsafe { cyg_client_feed_packet(ptr, packet.as_ptr(), packet.len() as i32) };
    let (mut a, mut b, mut name_len, mut data_len) = (0u32, 0u32, 0i32, 0i32);
    let mut name = [0u8; 16];
    let mut data = [0u8; 512];
    let mut pop = |cap: i32| unsafe {
        let kind = cyg_client_pop_event(
            ptr,
            &mut a,
            &mut b,
            name.as_mut_ptr(),
            16,
            &mut name_len,
            data.as_mut_ptr(),
            cap,
            &mut data_len,
        );
        (kind, name_len, data_len)
    };
    assert_eq!(pop(10), (EVENT_BUFFER_TOO_SMALL, -4, -300));
    assert_eq!(pop(512), (EVENT_MESSAGE, 4, 300));
    unsafe { cyg_client_free(ptr) };
}

#[test]
fn raw_timed_payload_is_not_mistaken_for_a_framed_delta() {
    let mut client = ClientState::new();
    // server_ms = 0x0201, input_seq = 5: starts with the same byte as a delta frame.
    let mut packet = vec![0x03];
    packet.extend_from_slice(&0x0201u32.to_le_bytes());
    packet.extend_from_slice(&5u32.to_le_bytes());
    packet.extend_from_slice(b"s");
    client.feed_packet(&packet);
    assert!(matches!(
        client.pop_event(),
        Some(ClientEvent::Timed { input_seq: 5, .. })
    ));
}
