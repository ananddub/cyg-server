//! Unit & C-ABI FFI tests for `cyg-client`.

use crate::core::{ClientEvent, ClientState, OP_REMOVE, OP_UPSERT, TAG_MESSAGE, TAG_SCHEMA, TAG_STATE, TAG_STATE_TIMED};
use crate::ffi::*;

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
    let n = unsafe { cyg_client_encode_msg(ptr, b"move".as_ptr(), 4, b"ok".as_ptr(), 2, out.as_mut_ptr(), 64) };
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
