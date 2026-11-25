//! Unit & C-ABI FFI tests for `cyg-client`.

use crate::core::{
    ClientEvent, ClientState, OP_REMOVE, OP_UPSERT, TAG_MESSAGE, TAG_SCHEMA, TAG_STATE,
    TAG_STATE_TIMED,
};
use crate::ffi::*;

// ADVERSARIAL: FFI alloc/dealloc + hostile packet must be memory-safe.
#[test]
fn adversarial_ffi_lifecycle_and_hostile_packets() {
    for len in [1i32, 2, 7, 1024, 64 * 1024] {
        let p = cyg_client_alloc(len);
        assert!(!p.is_null(), "alloc({len}) returned null");
        // SAFETY: p came from cyg_client_alloc with the same len.
        unsafe { cyg_client_dealloc(p, len) };
    }

    let c = cyg_client_new();
    assert!(!c.is_null());
    // Hostile/garbage packet: must not panic or read out of bounds.
    let junk = [0xFFu8; 256];
    // SAFETY: c is a valid ClientState pointer; junk is a valid 256-byte buffer.
    unsafe { cyg_client_feed_packet(c, junk.as_ptr(), junk.len() as i32) };
    // SAFETY: c is still valid.
    assert_eq!(unsafe { cyg_client_pending_events(c) }, 0);
    // SAFETY: c is freed exactly once.
    unsafe { cyg_client_free(c) };
}

#[test]
fn schema_state_message_and_timed_roundtrip() {
    let mut c = ClientState::new();

    // 1. Schema descriptor
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x,1:1:hp,2:4:name");
    c.feed_packet(&schema);
    assert_eq!(c.pop_event(), Some(ClientEvent::SchemaReady));

    // 2. State upsert (f32 x=12.5, i32 hp=100, str name="bob")
    let mut delta = vec![TAG_STATE];
    delta.push(OP_UPSERT);
    delta.extend_from_slice(&7i32.to_le_bytes());
    delta.push(0);
    delta.push(2);
    delta.extend_from_slice(&12.5f32.to_le_bytes());

    delta.push(OP_UPSERT);
    delta.extend_from_slice(&7i32.to_le_bytes());
    delta.push(1);
    delta.push(1);
    delta.extend_from_slice(&100i32.to_le_bytes());

    delta.push(OP_UPSERT);
    delta.extend_from_slice(&7i32.to_le_bytes());
    delta.push(2);
    delta.push(4);
    delta.extend_from_slice(&3u16.to_le_bytes());
    delta.extend_from_slice(b"bob");

    c.feed_packet(&delta);
    assert_eq!(c.pop_event(), Some(ClientEvent::StateUpdated));
    assert_eq!(c.get_f32(7, "x"), Some(12.5));
    assert_eq!(c.get_i32(7, "hp"), Some(100));
    assert_eq!(c.get_str(7, "name"), Some("bob"));

    // 3. Message & Timed state
    let mut msg = vec![TAG_MESSAGE, 4, 0];
    msg.extend_from_slice(b"chat");
    msg.extend_from_slice(b"hi");
    c.feed_packet(&msg);
    assert_eq!(
        c.pop_event(),
        Some(ClientEvent::Message {
            kind: "chat".into(),
            payload: b"hi".to_vec()
        })
    );

    let mut timed = vec![TAG_STATE_TIMED];
    timed.extend_from_slice(&500u32.to_le_bytes());
    timed.extend_from_slice(&9u32.to_le_bytes());
    timed.push(42);
    c.feed_packet(&timed);
    assert_eq!(
        c.pop_event(),
        Some(ClientEvent::Timed {
            server_ms: 500,
            input_seq: 9,
            payload: vec![42]
        })
    );

    // 4. Remove entity
    let mut rem = vec![TAG_STATE, OP_REMOVE];
    rem.extend_from_slice(&7i32.to_le_bytes());
    c.feed_packet(&rem);
    assert_eq!(c.pop_event(), Some(ClientEvent::EntityRemoved(7)));
    assert_eq!(c.pop_event(), Some(ClientEvent::StateUpdated));
    assert_eq!(c.entity_count(), 0);
}

#[test]
fn ffi_c_abi_roundtrip() {
    let ptr = cyg_client_new();
    let mut out = [0u8; 64];
    let n = unsafe {
        cyg_client_encode_msg(
            ptr,
            b"move".as_ptr(),
            4,
            b"ok".as_ptr(),
            2,
            out.as_mut_ptr(),
            64,
        )
    };
    assert!(n > 8);
    assert_eq!(out[0], 1); // OPCODE_INPUT
    assert_eq!(out[8], TAG_MESSAGE);

    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    unsafe { cyg_client_feed_packet(ptr, schema.as_ptr(), schema.len() as i32) };

    let mut delta = vec![TAG_STATE, OP_UPSERT];
    delta.extend_from_slice(&1i32.to_le_bytes());
    delta.push(0);
    delta.push(2);
    delta.extend_from_slice(&9.5f32.to_le_bytes());
    unsafe { cyg_client_feed_packet(ptr, delta.as_ptr(), delta.len() as i32) };

    let mut x = 0.0f32;
    let ok = unsafe { cyg_client_get_f32(ptr, 1, b"x".as_ptr(), 1, &mut x) };
    assert_eq!(ok, 1);
    assert_eq!(x, 9.5);

    unsafe { cyg_client_free(ptr) };
}

#[test]
fn prediction_reconciliation_smooth_decay_and_interp() {
    let ptr = cyg_client_new();

    // Predict 3 inputs: seq 1, 2, 3 (dx=10, dt=0.1 => +1.0 each, total x=3.0)
    unsafe {
        cyg_client_predict_input(ptr, 1, 10.0, 0.0, 0.0, 0.1);
        cyg_client_predict_input(ptr, 2, 10.0, 0.0, 0.0, 0.1);
        cyg_client_predict_input(ptr, 3, 10.0, 0.0, 0.0, 0.1);
    }

    // Server acks seq=1 at authoritative x=0.8 (0.2 behind predicted 1.0)
    // Remaining unacked inputs (2, 3) replay +2.0 => reconciled pos = 2.8, error_offset = +0.2
    unsafe { cyg_client_reconcile(ptr, 1, 0.8, 0.0, 0.0) };

    let mut xyz = [0.0f32; 3];
    unsafe { cyg_client_step_visual(ptr, 0.0, 10.0, xyz.as_mut_ptr()) };
    assert!((xyz[0] - 3.0).abs() < 1e-4);

    // Smooth visual decay converges toward 2.8
    for _ in 0..30 {
        unsafe { cyg_client_step_visual(ptr, 0.05, 10.0, xyz.as_mut_ptr()) };
    }
    assert!((xyz[0] - 2.8).abs() < 1e-3);

    // Remote entity interpolation
    unsafe {
        cyg_client_interp_push(ptr, 99, 100, 0.0, 0.0, 0.0);
        cyg_client_interp_push(ptr, 99, 200, 10.0, 20.0, 0.0);
    }
    let mut rpos = [0.0f32; 3];
    let hit = unsafe { cyg_client_interp_sample(ptr, 99, 150.0, rpos.as_mut_ptr()) };
    assert_eq!(hit, 1);
    assert!((rpos[0] - 5.0).abs() < 1e-4);
    assert!((rpos[1] - 10.0).abs() < 1e-4);

    unsafe { cyg_client_free(ptr) };
}

#[test]
fn native_udp_connect_send_and_poll_roundtrip() {
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = server.local_addr().unwrap().to_string();

    let ptr = cyg_client_new();
    let ok = unsafe { cyg_client_connect_udp(ptr, addr.as_ptr(), addr.len() as i32) };
    assert_eq!(ok, 1);

    let sent = unsafe { cyg_client_send_msg(ptr, b"ping".as_ptr(), 4, b"hi".as_ptr(), 2) };
    assert_eq!(sent, 1);

    let mut buf = [0u8; 256];
    let (n, peer) = server.recv_from(&mut buf).unwrap();
    assert!(n > 8);
    assert_eq!(buf[0], 1); // OPCODE_INPUT
    assert_eq!(buf[8], TAG_MESSAGE);

    // Server sends back a schema + state delta frame over UDP
    let mut pkt = vec![3u8, 0, 1, 0, 0, 0, 0, 0, TAG_SCHEMA];
    pkt.extend_from_slice(b"0:2:x");
    server.send_to(&pkt, peer).unwrap();

    std::thread::sleep(std::time::Duration::from_millis(5));
    let polled = unsafe { cyg_client_poll(ptr) };
    assert_eq!(polled, 1);
    assert_eq!(unsafe { cyg_client_pending_events(ptr) }, 1);

    unsafe {
        cyg_client_disconnect(ptr);
        cyg_client_free(ptr);
    }
}

#[test]
fn voice_packet_encode_and_decode_roundtrip() {
    use crate::core::{ClientEvent, ClientState, OPCODE_VOICE};

    let mut st = ClientState::new();
    let encoded = st.encode_voice(b"opus-bytes");
    assert_eq!(encoded[0], OPCODE_VOICE);
    assert_eq!(&encoded[8..], b"opus-bytes");

    let mut inbound = vec![OPCODE_VOICE, 0, 1, 0, 0, 0, 0, 0];
    inbound.extend_from_slice(&0.75f32.to_le_bytes());
    inbound.push(5);
    inbound.extend_from_slice(b"alice");
    inbound.extend_from_slice(b"opus-bytes");

    st.feed_packet(&inbound);
    let ev = st.pop_event().expect("expected voice event");
    assert_eq!(
        ev,
        ClientEvent::Voice {
            speaker: "alice".to_string(),
            gain: 0.75,
            payload: b"opus-bytes".to_vec(),
        }
    );
}
