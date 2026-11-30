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

mod prop_tests {
    use crate::core::ClientState;
    use crate::prediction::{InterpBuffer, PredictionState};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_feed_packet_arbitrary_bytes_never_panics(
            data in prop::collection::vec(any::<u8>(), 0..1024)
        ) {
            let mut st = ClientState::new();
            st.feed_packet(&data);
            while st.pop_event().is_some() {}
        }

        #[test]
        fn proptest_encode_input_voice_message_never_panics(
            reliable in any::<bool>(),
            tick in any::<u32>(),
            kind in ".{0,32}",
            payload in prop::collection::vec(any::<u8>(), 0..512),
        ) {
            let mut st = ClientState::new();
            let inp = st.encode_input(reliable, tick, &payload);
            prop_assert!(inp.len() >= 8 + payload.len());
            let voice = st.encode_voice(&payload);
            prop_assert_eq!(voice.len(), 8 + payload.len());
            let msg = st.encode_message(&kind, &payload);
            prop_assert!(msg.len() >= 8 + payload.len());
        }

        #[test]
        fn proptest_client_predictor_reconcile_and_smooth_stay_finite(
            steps in prop::collection::vec(
                (-50.0f32..50.0f32, -50.0f32..50.0f32, -50.0f32..50.0f32, 0.001f32..0.1f32),
                1..25
            ),
            server_pos in [-100.0f32..100.0f32, -100.0f32..100.0f32, -100.0f32..100.0f32],
        ) {
            let mut pred = PredictionState::new();
            for (i, (dx, dy, dz, dt)) in steps.iter().enumerate() {
                pred.push_and_predict((i + 1) as u32, *dx, *dy, *dz, *dt);
            }
            let ack = (steps.len() / 2).max(1) as u32;
            pred.reconcile(ack, server_pos[0], server_pos[1], server_pos[2]);
            pred.smooth_visual(0.016, 10.0);
            prop_assert!(pred.visual[0].is_finite());
            prop_assert!(pred.visual[1].is_finite());
            prop_assert!(pred.visual[2].is_finite());
        }

        #[test]
        fn proptest_snapshot_interpolator_sample_bounds(
            t0 in 0u32..1000,
            dt in 10u32..200,
            p0 in [-100.0f32..100.0f32, -100.0f32..100.0f32, -100.0f32..100.0f32],
            p1 in [-100.0f32..100.0f32, -100.0f32..100.0f32, -100.0f32..100.0f32],
            frac in 0.0f32..=1.0f32,
        ) {
            let mut interp = InterpBuffer::default();
            interp.push_snapshot(1, t0, p0[0], p0[1], p0[2]);
            interp.push_snapshot(1, t0 + dt, p1[0], p1[1], p1[2]);

            let render_ms = t0 as f32 + (dt as f32) * frac;
            let sample = interp.sample(1, render_ms).expect("2 snapshots must sample");
            for axis in 0..3 {
                let lo = p0[axis].min(p1[axis]) - 1e-3;
                let hi = p0[axis].max(p1[axis]) + 1e-3;
                prop_assert!(
                    sample[axis] >= lo && sample[axis] <= hi,
                    "axis {} out of [{}, {}]: {}",
                    axis, lo, hi, sample[axis]
                );
            }
        }
    }
}

mod turmoil_tests {
    use crate::core::{ClientEvent, ClientState, OPCODE_VOICE};
    use std::time::Duration;

    #[test]
    fn turmoil_client_state_voice_and_input_roundtrip_under_jitter() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(50))
            .build();

        sim.host("game-srv", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9020").await?;
            let mut buf = [0u8; 1024];
            let (n, peer) = sock.recv_from(&mut buf).await?;
            assert!(n >= 8);

            // Reply with a Voice packet for ClientState::feed_packet
            let mut reply = vec![OPCODE_VOICE, 0, 1, 0, 0, 0, 0, 0];
            reply.extend_from_slice(&0.9f32.to_le_bytes());
            reply.push(3);
            reply.extend_from_slice(b"bob");
            reply.extend_from_slice(b"hi-opus");
            sock.send_to(&reply, peer).await?;
            Ok(())
        });

        sim.client("game-cli", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut st = ClientState::new();
            let pkt = st.encode_input(true, 1, b"wsad");
            sock.send_to(&pkt, "game-srv:9020").await?;

            let mut buf = [0u8; 1024];
            let (n, _) = sock.recv_from(&mut buf).await?;
            st.feed_packet(&buf[..n]);
            assert_eq!(
                st.pop_event(),
                Some(ClientEvent::Voice {
                    speaker: "bob".into(),
                    gain: 0.9,
                    payload: b"hi-opus".to_vec(),
                })
            );
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_client_partition_blocks_then_repair_recovers() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(40))
            .build();

        sim.host("cli-srv", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9021").await?;
            let mut buf = [0u8; 512];
            let (n, peer) = sock.recv_from(&mut buf).await?;
            sock.send_to(&buf[..n], peer).await?;
            Ok(())
        });

        sim.client("cli-node", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut st = ClientState::new();
            let pkt = st.encode_input(false, 5, b"move");

            turmoil::partition("cli-node", "cli-srv");
            let _ = sock.send_to(&pkt, "cli-srv:9021").await;
            let mut buf = [0u8; 512];
            assert!(
                tokio::time::timeout(Duration::from_millis(100), sock.recv_from(&mut buf))
                    .await
                    .is_err()
            );

            turmoil::repair("cli-node", "cli-srv");
            sock.send_to(&pkt, "cli-srv:9021").await?;
            let (n, _) = sock.recv_from(&mut buf).await?;
            assert_eq!(&buf[..n], pkt.as_slice());
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn op_remove_clears_entity_smoothing_interp_predictor_and_readd_fires_change_new() {
        use super::*;
        use crate::changes::{CHANGE_GONE, CHANGE_NEW, NodeKind};
        use crate::interpolation::FieldRule;
        use engine_webrtc_protocol::state::kind::{F32 as KIND_F32, I32 as KIND_I32};

        let mut c = ClientState::new();
        c.track_changes();

        // Register schema: field 0 = x (f32 = 2), field 1 = hand (i32 = 1)
        let mut schema = vec![TAG_SCHEMA];
        schema.extend_from_slice(b"0:2:x,1:1:hand");
        c.feed_packet(&schema);

        c.interpolate("x", FieldRule::default());
        c.predict(7, vec![("x".into(), FieldRule::default())]);

        // Initial upsert of entity 7
        let mut upsert = vec![TAG_STATE, OP_UPSERT];
        upsert.extend_from_slice(&7i32.to_le_bytes());
        upsert.push(0);
        upsert.push(KIND_F32);
        upsert.extend_from_slice(&12.5f32.to_le_bytes());
        upsert.push(OP_UPSERT);
        upsert.extend_from_slice(&7i32.to_le_bytes());
        upsert.push(1);
        upsert.push(KIND_I32);
        upsert.extend_from_slice(&42i32.to_le_bytes());
        c.feed_packet(&upsert);
        c.interp.push_snapshot(7, 100, 12.5, 0.0, 0.0);

        assert_eq!(c.entity_ids().as_slice(), &[7]);
        assert_eq!(c.get_f32(7, "x"), Some(12.5));
        assert_eq!(c.get_i32(7, "hand"), Some(42));
        assert!(c.prediction_server().is_some());
        assert!(c.interp.sample(7, 100.0).is_some());
        let _ = c.take_changes();
        while c.pop_event().is_some() {}

        // OP_REMOVE entity 7 -> clears entity, smooth, interp, predictor, emits CHANGE_GONE + 1 EntityRemoved
        let mut rem = vec![TAG_STATE, OP_REMOVE];
        rem.extend_from_slice(&7i32.to_le_bytes());
        c.feed_packet(&rem);

        assert!(c.entity_ids().is_empty());
        assert_eq!(c.get_f32(7, "x"), None);
        assert_eq!(c.get_i32(7, "hand"), None);
        assert!(c.prediction_server().is_none());
        assert!(c.interp.sample(7, 100.0).is_none());

        let mut removed_events = 0;
        while let Some(ev) = c.pop_event() {
            if ev == ClientEvent::EntityRemoved(7) {
                removed_events += 1;
            }
        }
        assert_eq!(removed_events, 1);

        let changes = c.take_changes().expect("expected CHANGE_GONE batch");
        assert_eq!(changes[4], CHANGE_GONE);
        assert_eq!(&changes[5..9], &7i32.to_le_bytes());

        // Re-upsert entity 7 -> emits CHANGE_NEW (NodeKind::Entity) so onAdd fires
        c.feed_packet(&upsert);
        assert_eq!(c.entity_ids().as_slice(), &[7]);
        assert_eq!(c.get_i32(7, "hand"), Some(42));
        let readd_changes = c.take_changes().expect("expected CHANGE_NEW batch");
        assert_eq!(readd_changes[4], CHANGE_NEW);
        assert_eq!(&readd_changes[5..9], &7i32.to_le_bytes());
        assert_eq!(readd_changes[9], NodeKind::Entity as u8);
    }
}
