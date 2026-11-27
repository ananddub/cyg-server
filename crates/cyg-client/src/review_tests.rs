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

/// A state operation delayed by loss must not overwrite a newer one.
#[test]
fn reliable_udp_state_is_applied_in_send_order() {
    use engine_webrtc_protocol::{FrameFlags, Opcode, encode_frame};
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut client = ClientState::new();
    client
        .connect_udp(&server.local_addr().unwrap().to_string())
        .unwrap();
    client.send_input_net(false, 0, b"hello");
    let mut buf = [0u8; 64];
    let (_, peer) = server.recv_from(&mut buf).unwrap();

    let mut scratch = bytes::BytesMut::new();
    let mut frame = |seq: u16, kind: &str| {
        let body = message(kind, b"");
        encode_frame(
            Opcode::Delta,
            FrameFlags::RELIABLE.bits(),
            seq,
            0,
            &body,
            &mut scratch,
        )
    };
    for packet in [frame(2, "second"), frame(3, "third"), frame(1, "first")] {
        server.send_to(&packet, peer).unwrap();
    }
    let mut kinds = Vec::new();
    for _ in 0..200 {
        client.poll_net();
        while let Some(ClientEvent::Message { kind, .. }) = client.pop_event() {
            kinds.push(kind);
        }
        if kinds.len() == 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(kinds, ["first", "second", "third"]);
}
