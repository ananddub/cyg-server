use super::*;
use bytes::Bytes;

// ─── ADVERSARIAL: ARQ must give up after max_retries and free the slot ───────
#[test]
fn adversarial_reliable_udp_retransmit_cap_frees_inflight_slot() {
    let mut st = ReliableUdpState::new();
    let seq = st.next_tx_seq();
    st.track_sent(seq, Bytes::from_static(b"never-acked"), 0);
    assert_eq!(st.in_flight_count(), 1);

    let mut resent = 0usize;
    let mut now = 0u64;
    for _ in 0..20 {
        now += 1_000;
        resent += st.collect_retransmits(now, 1_000, 3).len();
    }
    assert_eq!(resent, 3, "retransmit cap must be exactly max_retries");
    assert_eq!(
        st.in_flight_count(),
        0,
        "BUG-22: permanently un-acked packet leaked in the in-flight queue"
    );
}
use bytes::BytesMut;
use engine_webrtc_protocol::{MAX_FRAME, Opcode, decode_frame, encode_frame};

#[test]
fn mio_udp_transport_reuseport_and_protocol_roundtrip() {
    let mut server =
        MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true).unwrap();
    let client =
        MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false).unwrap();

    let mut poller = MioPoller::new(16).unwrap();
    poller.register_udp(&mut server).unwrap();

    let mut scratch = BytesMut::new();
    let pkt = encode_frame(Opcode::Input, 0, 7, 100, b"wsad", &mut scratch);

    client.try_send_to(server.local_addr(), &pkt).unwrap();
    assert!(
        poller
            .poll_readable(Some(std::time::Duration::from_millis(200)))
            .unwrap()
    );

    let mut buf = [0u8; MAX_FRAME];
    let (n, from_addr) = server.try_recv_from(&mut buf).unwrap().unwrap();
    assert_eq!(from_addr, client.local_addr());

    let (hdr, body) = decode_frame(&buf[..n]).unwrap();
    assert_eq!(hdr.opcode().unwrap(), Opcode::Input);
    assert_eq!(hdr.seq, 7);
    assert_eq!(body, b"wsad");
}

#[test]
fn webrtc_str0m_rejects_invalid_sdp_cleanly() {
    let err = WebRtcPeer::from_offer("not-valid-sdp", &[]);
    assert!(matches!(err, Err(NetError::WebRtc(_))));
}

#[test]
fn mio_websocket_binary_lane_roundtrip() {
    let mut listener = MioWsListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr();

    let server_thread = std::thread::spawn(move || {
        let mut poller = MioPoller::new(8).unwrap();
        poller
            .register_readable(listener.listener_mut(), WS_LISTENER_TOKEN.0)
            .unwrap();
        let mut conn: Option<MioWsConn> = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            let mut got_accept = false;
            let mut got_peer = false;
            let _ = poller.poll_tokens(Some(std::time::Duration::from_millis(10)), |tok, r, _| {
                if r && tok == WS_LISTENER_TOKEN {
                    got_accept = true;
                } else if r {
                    got_peer = true;
                }
            });
            if got_accept && let Ok(Some((stream, _))) = listener.try_accept() {
                let mut c = MioWsConn::accept(stream);
                if let Some(s) = c.stream_mut() {
                    let _ = poller.register_readable(s, WS_PEER_TOKEN_BASE);
                }
                conn = Some(c);
            }
            if let Some(ref mut c) = conn {
                let msgs = c.drain_messages();
                if !msgs.is_empty() {
                    assert_eq!(msgs[0], b"hello-ws");
                    assert!(c.send_binary(bytes::Bytes::from_static(b"ack-ws")));
                    break;
                }
            }
        }
    });

    let (mut client, _) = tungstenite::connect(format!("ws://{addr}/ws/arena?seatToken=t1")).unwrap();
    client
        .send(tungstenite::Message::Binary(b"hello-ws".to_vec().into()))
        .unwrap();
    let reply = client.read().unwrap();
    assert_eq!(reply.into_data().as_ref(), b"ack-ws");

    server_thread.join().unwrap();
}

#[test]
fn quic_self_signed_engine_initializes() {
    let engine = QuicEngine::server_self_signed("localhost").unwrap();
    assert_eq!(engine.connection_count(), 0);
}

#[test]
fn reliable_udp_retransmits_acks_and_deduplicates() {
    let mut sender = ReliableUdpState::new();
    let s1 = sender.next_tx_seq();
    let s2 = sender.next_tx_seq();
    sender.track_sent(s1, bytes::Bytes::from_static(b"p1"), 100);
    sender.track_sent(s2, bytes::Bytes::from_static(b"p2"), 100);
    assert_eq!(sender.in_flight_count(), 2);

    // Before RTO (50ms) -> no retransmit
    assert!(sender.collect_retransmits(120, 50, 5).is_empty());

    // After RTO -> both packets queued for retransmit
    let resends = sender.collect_retransmits(160, 50, 5);
    assert_eq!(resends.len(), 2);

    // Receiver receives s2 first (out-of-order), then s1, then duplicate s1
    let mut receiver = ReliableUdpState::new();
    let (fresh2, ack2) = receiver.on_receive(s2);
    assert!(fresh2);
    assert_eq!(ack2.ack_seq, s2);

    let (fresh1, ack1) = receiver.on_receive(s1);
    assert!(fresh1);
    assert_eq!(ack1.ack_seq, s2);
    assert_eq!(ack1.ack_bitfield & 1, 1); // s1 is 1 behind s2!

    let (dup1, _) = receiver.on_receive(s1);
    assert!(!dup1);

    // Sender processes AckFrame -> both s1 and s2 cleared from in_flight!
    sender.on_ack(ack1.ack_seq, ack1.ack_bitfield);
    assert_eq!(sender.in_flight_count(), 0);
}

#[test]
fn reliable_udp_adaptive_rto_tracks_rtt() {
    let mut state = ReliableUdpState::new();
    assert_eq!(state.rto_ms(), 50);

    // High RTT sample (120ms) increases RTO above default 50ms
    let s1 = state.next_tx_seq();
    state.track_sent(s1, bytes::Bytes::from_static(b"hi"), 100);
    state.on_ack_at(s1, 0, 220);
    assert!(state.rto_ms() > 120);

    // Repeated low RTT samples (5ms) pull RTO down toward 20ms floor
    for i in 0..32u64 {
        let s = state.next_tx_seq();
        let t0 = 300 + i * 10;
        state.track_sent(s, bytes::Bytes::from_static(b"lo"), t0);
        state.on_ack_at(s, 0, t0 + 5);
    }
    assert_eq!(state.rto_ms(), 20);
}

#[test]
fn prod_reliable_udp_duplicate_seq_rejected_and_bitfield_tracks_out_of_order() {
    let mut st = ReliableUdpState::new();
    let (is_new_1, _) = st.on_receive(10);
    assert!(is_new_1);
    let (is_new_dup, _) = st.on_receive(10);
    assert!(!is_new_dup, "duplicate seq 10 must be rejected");

    // Out-of-order seq 12, then 11
    let (is_new_12, _) = st.on_receive(12);
    assert!(is_new_12);
    let (is_new_11, ack) = st.on_receive(11);
    assert!(is_new_11);
    assert_eq!(ack.ack_seq, 12);
}
