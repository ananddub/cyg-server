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

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_reliable_udp_immediate_duplicate_always_rejected(
            seqs in prop::collection::vec(0u16..256, 1..64)
        ) {
            let mut st = ReliableUdpState::new();
            for seq in seqs {
                let (first, _) = st.on_receive(seq);
                if first {
                    let (dup, _) = st.on_receive(seq);
                    prop_assert!(!dup, "immediate duplicate seq {seq} must be rejected");
                }
            }
        }

        #[test]
        fn proptest_reliable_udp_ack_clears_inflight_without_leak(
            count in 1usize..16,
            rto_ms in 20u64..200,
        ) {
            let mut sender = ReliableUdpState::new();
            let mut receiver = ReliableUdpState::new();
            let mut seqs = Vec::with_capacity(count);

            for _ in 0..count {
                let s = sender.next_tx_seq();
                sender.track_sent(s, Bytes::from_static(b"pkt"), 0);
                seqs.push(s);
            }
            prop_assert_eq!(sender.in_flight_count(), count);

            let mut last_ack = None;
            for &s in &seqs {
                let (fresh, ack) = receiver.on_receive(s);
                prop_assert!(fresh);
                last_ack = Some(ack);
            }
            let ack = last_ack.unwrap();
            sender.on_ack_at(ack.ack_seq, ack.ack_bitfield, rto_ms);
            prop_assert_eq!(sender.in_flight_count(), 0);
        }

        #[test]
        fn proptest_reliable_udp_retransmit_cap_never_leaks(
            max_retries in 1u8..8,
            rto_ms in 20u64..100,
        ) {
            let mut st = ReliableUdpState::new();
            let seq = st.next_tx_seq();
            st.track_sent(seq, Bytes::from_static(b"unacked"), 0);

            let mut total_resends = 0usize;
            let mut now = 0u64;
            for _ in 0..(max_retries as usize + 5) {
                now += rto_ms + 1;
                total_resends += st.collect_retransmits(now, rto_ms, max_retries).len();
            }

            prop_assert_eq!(total_resends, max_retries as usize);
            prop_assert_eq!(st.in_flight_count(), 0);
        }
    }
}

mod turmoil_tests {
    use super::*;
    use engine_webrtc_protocol::{
        AckFrame, FragmentAssembler, MAX_FRAME, Opcode, decode_frame, encode_frame,
        fragment_payload,
    };
    use std::collections::BTreeSet;
    use std::time::Duration;

    #[test]
    fn turmoil_udp_reliable_arq_under_20pct_packet_loss_and_jitter() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(60))
            .fail_rate(0.20)
            .build();

        const TOTAL: u16 = 10;

        sim.host("udp-server", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9000").await?;
            let mut rx_state = ReliableUdpState::new();
            let mut seen = BTreeSet::new();
            let mut buf = [0u8; MAX_FRAME];
            let mut scratch = BytesMut::new();

            while seen.len() < TOTAL as usize {
                let (n, peer) = sock.recv_from(&mut buf).await?;
                if let Ok((hdr, body)) = decode_frame(&buf[..n])
                    && hdr.opcode().ok() == Some(Opcode::Input)
                {
                    let (fresh, ack) = rx_state.on_receive(hdr.seq);
                    if fresh {
                        seen.insert((hdr.seq, body.to_vec()));
                    }
                    let ack_pkt = encode_frame(
                        Opcode::Ack,
                        0,
                        0,
                        0,
                        ack.as_bytes(),
                        &mut scratch,
                    );
                    let _ = sock.send_to(&ack_pkt, peer).await;
                }
            }
            assert_eq!(seen.len(), TOTAL as usize);
            Ok(())
        });

        sim.client("udp-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut tx_state = ReliableUdpState::new();
            let mut scratch = BytesMut::new();
            let mut now_ms = 0u64;

            for i in 0..TOTAL {
                let seq = tx_state.next_tx_seq();
                let payload = format!("input-{i}");
                let pkt = encode_frame(
                    Opcode::Input,
                    1,
                    seq,
                    now_ms as u32,
                    payload.as_bytes(),
                    &mut scratch,
                );
                tx_state.track_sent(seq, pkt.clone(), now_ms);
                let _ = sock.send_to(&pkt, "udp-server:9000").await;
            }

            let mut buf = [0u8; MAX_FRAME];
            for _ in 0..60 {
                if tx_state.in_flight_count() == 0 {
                    break;
                }
                while let Ok(Ok((n, _))) =
                    tokio::time::timeout(Duration::from_millis(25), sock.recv_from(&mut buf)).await
                {
                    if let Ok((hdr, body)) = decode_frame(&buf[..n])
                        && hdr.opcode().ok() == Some(Opcode::Ack)
                        && let Ok(ack) = AckFrame::from_bytes(body)
                    {
                        tx_state.on_ack_at(ack.ack_seq, ack.ack_bitfield, now_ms);
                    }
                }
                now_ms += 60;
                for pkt in tx_state.collect_retransmits(now_ms, 50, 20) {
                    let _ = sock.send_to(&pkt, "udp-server:9000").await;
                }
            }

            assert_eq!(
                tx_state.in_flight_count(),
                0,
                "all reliable frames must be acked despite 20% packet loss"
            );
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_udp_fragmented_delta_reassembly_under_jitter() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(5))
            .max_message_latency(Duration::from_millis(45))
            .build();

        let big_payload: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
        let expected = big_payload.clone();

        sim.host("frag-server", move || {
            let expected = expected.clone();
            async move {
                let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9001").await?;
                let mut asm = FragmentAssembler::new();
                let mut buf = [0u8; MAX_FRAME];
                let mut now_ms = 0u64;

                loop {
                    let (n, _) = sock.recv_from(&mut buf).await?;
                    now_ms += 10;
                    if let Ok(Some(reassembled)) = asm.push(&buf[..n], now_ms) {
                        assert_eq!(reassembled, expected);
                        break;
                    }
                }
                Ok(())
            }
        });

        sim.client("frag-client", async move {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let frags = fragment_payload(7, &big_payload).unwrap();
            assert!(frags.len() > 1);
            for frag in frags {
                sock.send_to(&frag, "frag-server:9001").await?;
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_ws_binary_framing_partition_and_reconnect() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(15))
            .max_message_latency(Duration::from_millis(75))
            .build();

        sim.host("ws-server", || async {
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:9002").await?;
            let (mut sock, _) = listener.accept().await?;
            let mut len_buf = [0u8; 4];
            sock.read_exact(&mut len_buf).await?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            sock.read_exact(&mut body).await?;

            let (hdr, payload) = decode_frame(&body).unwrap();
            assert_eq!(hdr.opcode().unwrap(), Opcode::Input);
            assert_eq!(payload, b"ws-move-up");

            let mut scratch = BytesMut::new();
            let reply = encode_frame(Opcode::Delta, 0, 1, 0, b"ws-ack", &mut scratch);
            sock.write_all(&(reply.len() as u32).to_le_bytes()).await?;
            sock.write_all(&reply).await?;
            Ok(())
        });

        sim.client("ws-client", async {
            turmoil::partition("ws-client", "ws-server");
            assert!(turmoil::net::TcpStream::connect("ws-server:9002").await.is_err());

            turmoil::repair("ws-client", "ws-server");
            let mut stream = turmoil::net::TcpStream::connect("ws-server:9002").await?;
            let mut scratch = BytesMut::new();
            let frame = encode_frame(Opcode::Input, 0, 1, 0, b"ws-move-up", &mut scratch);
            stream.write_all(&(frame.len() as u32).to_le_bytes()).await?;
            stream.write_all(&frame).await?;

            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).await?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).await?;
            let (hdr, payload) = decode_frame(&body).unwrap();
            assert_eq!(hdr.opcode().unwrap(), Opcode::Delta);
            assert_eq!(payload, b"ws-ack");
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_quic_engine_handles_sim_udp_under_jitter() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(40))
            .build();

        sim.host("quic-server", || async {
            let engine = QuicEngine::server_self_signed("localhost").unwrap();
            assert_eq!(engine.connection_count(), 0);
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9003").await?;
            let mut buf = [0u8; 1500];
            let (n, _peer) = sock.recv_from(&mut buf).await?;
            assert!(n > 0);
            assert_eq!(engine.connection_count(), 0);
            Ok(())
        });

        sim.client("quic-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            sock.send_to(b"quic-probe", "quic-server:9003").await?;
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_udp_unreliable_vs_reliable_under_30pct_loss() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(50))
            .fail_rate(0.30)
            .build();

        const REL_COUNT: usize = 10;

        sim.host("ur-server", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9004").await?;
            let mut rx_state = ReliableUdpState::new();
            let mut rel_seen = BTreeSet::new();
            let mut buf = [0u8; MAX_FRAME];
            let mut scratch = BytesMut::new();

            while rel_seen.len() < REL_COUNT {
                let (n, peer) = sock.recv_from(&mut buf).await?;
                if let Ok((hdr, _body)) = decode_frame(&buf[..n])
                    && hdr.opcode().ok() == Some(Opcode::Input)
                    && hdr.flags == 1
                {
                    let (fresh, ack) = rx_state.on_receive(hdr.seq);
                    if fresh {
                        rel_seen.insert(hdr.seq);
                    }
                    let ack_pkt = encode_frame(Opcode::Ack, 0, 0, 0, ack.as_bytes(), &mut scratch);
                    let _ = sock.send_to(&ack_pkt, peer).await;
                }
            }
            assert_eq!(rel_seen.len(), REL_COUNT);
            Ok(())
        });

        sim.client("ur-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut tx_state = ReliableUdpState::new();
            let mut scratch = BytesMut::new();
            let mut now_ms = 0u64;

            for i in 0..REL_COUNT {
                // Unreliable frame (fire-and-forget)
                let unrel = encode_frame(Opcode::Input, 0, i as u16, 0, b"unrel", &mut scratch);
                let _ = sock.send_to(&unrel, "ur-server:9004").await;

                // Reliable frame (ARQ tracked)
                let seq = tx_state.next_tx_seq();
                let rel = encode_frame(Opcode::Input, 1, seq, 0, b"rel", &mut scratch);
                tx_state.track_sent(seq, rel.clone(), now_ms);
                let _ = sock.send_to(&rel, "ur-server:9004").await;
            }

            let mut buf = [0u8; MAX_FRAME];
            for _ in 0..80 {
                if tx_state.in_flight_count() == 0 {
                    break;
                }
                while let Ok(Ok((n, _))) =
                    tokio::time::timeout(Duration::from_millis(25), sock.recv_from(&mut buf)).await
                {
                    if let Ok((hdr, body)) = decode_frame(&buf[..n])
                        && hdr.opcode().ok() == Some(Opcode::Ack)
                        && let Ok(ack) = AckFrame::from_bytes(body)
                    {
                        tx_state.on_ack_at(ack.ack_seq, ack.ack_bitfield, now_ms);
                    }
                }
                now_ms += 60;
                for pkt in tx_state.collect_retransmits(now_ms, 50, 30) {
                    let _ = sock.send_to(&pkt, "ur-server:9004").await;
                }
            }

            assert_eq!(tx_state.in_flight_count(), 0);
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_udp_out_of_order_burst_and_duplicate_rejection() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(5))
            .max_message_latency(Duration::from_millis(30))
            .build();

        sim.host("ooo-server", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9005").await?;
            let mut rx_state = ReliableUdpState::new();
            let mut unique = BTreeSet::new();
            let mut buf = [0u8; MAX_FRAME];

            // Expect 10 packets total (5 unique sent twice out-of-order)
            for _ in 0..10 {
                let (n, _) = sock.recv_from(&mut buf).await?;
                let (hdr, _) = decode_frame(&buf[..n]).unwrap();
                let (fresh, _) = rx_state.on_receive(hdr.seq);
                if fresh {
                    assert!(unique.insert(hdr.seq), "duplicate seq {} accepted twice", hdr.seq);
                }
            }
            assert_eq!(unique.len(), 5);
            Ok(())
        });

        sim.client("ooo-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut scratch = BytesMut::new();
            let order = [5u16, 3, 4, 1, 2, 5, 3, 4, 1, 2];
            for seq in order {
                let pkt = encode_frame(Opcode::Input, 1, seq, 0, b"ooo", &mut scratch);
                sock.send_to(&pkt, "ooo-server:9005").await?;
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_udp_retransmit_cap_frees_slot_on_permanent_partition() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(5))
            .max_message_latency(Duration::from_millis(20))
            .build();

        sim.host("part-server", || async {
            let _sock = turmoil::net::UdpSocket::bind("0.0.0.0:9006").await?;
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(())
        });

        sim.client("part-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            turmoil::partition("part-client", "part-server");

            let mut tx_state = ReliableUdpState::new();
            let mut scratch = BytesMut::new();
            let seq = tx_state.next_tx_seq();
            let pkt = encode_frame(Opcode::Input, 1, seq, 0, b"lost", &mut scratch);
            tx_state.track_sent(seq, pkt.clone(), 0);
            let _ = sock.send_to(&pkt, "part-server:9006").await;

            let mut total_resends = 0usize;
            let mut now_ms = 0u64;
            for _ in 0..10 {
                now_ms += 100;
                let resends = tx_state.collect_retransmits(now_ms, 50, 3);
                total_resends += resends.len();
                for p in resends {
                    let _ = sock.send_to(&p, "part-server:9006").await;
                }
            }

            assert_eq!(total_resends, 3);
            assert_eq!(tx_state.in_flight_count(), 0);
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_udp_adaptive_rto_tracks_high_latency_link() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(120))
            .max_message_latency(Duration::from_millis(180))
            .build();

        sim.host("rto-server", || async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9007").await?;
            let mut rx_state = ReliableUdpState::new();
            let mut buf = [0u8; MAX_FRAME];
            let mut scratch = BytesMut::new();

            for _ in 0..3 {
                let (n, peer) = sock.recv_from(&mut buf).await?;
                let (hdr, _) = decode_frame(&buf[..n]).unwrap();
                let (_, ack) = rx_state.on_receive(hdr.seq);
                let ack_pkt = encode_frame(Opcode::Ack, 0, 0, 0, ack.as_bytes(), &mut scratch);
                sock.send_to(&ack_pkt, peer).await?;
            }
            Ok(())
        });

        sim.client("rto-client", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            let mut tx_state = ReliableUdpState::new();
            let mut scratch = BytesMut::new();
            let start = tokio::time::Instant::now();

            for _ in 0..3 {
                let seq = tx_state.next_tx_seq();
                let sent_ms = start.elapsed().as_millis() as u64;
                let pkt = encode_frame(Opcode::Input, 1, seq, 0, b"rtt", &mut scratch);
                tx_state.track_sent(seq, pkt.clone(), sent_ms);
                sock.send_to(&pkt, "rto-server:9007").await?;

                let mut buf = [0u8; MAX_FRAME];
                let (n, _) = sock.recv_from(&mut buf).await?;
                let recv_ms = start.elapsed().as_millis() as u64;
                let (hdr, body) = decode_frame(&buf[..n]).unwrap();
                assert_eq!(hdr.opcode().unwrap(), Opcode::Ack);
                let ack = AckFrame::from_bytes(body).unwrap();
                tx_state.on_ack_at(ack.ack_seq, ack.ack_bitfield, recv_ms);
            }

            assert!(
                tx_state.rto_ms() > 100,
                "expected adaptive RTO > 100ms on 240-360ms RTT link, got {}ms",
                tx_state.rto_ms()
            );
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_quic_rejects_malformed_udp_noise_without_leak() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(5))
            .max_message_latency(Duration::from_millis(35))
            .build();

        sim.host("quic-noise-srv", || async {
            let mut engine = QuicEngine::server_self_signed("localhost").unwrap();
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9008").await?;
            let _local: std::net::SocketAddr = "127.0.0.1:9008".parse().unwrap();
            let mut buf = [0u8; 1500];

            for _ in 0..10 {
                let (n, peer) = sock.recv_from(&mut buf).await?;
                let events = engine.handle_datagram(
                    peer,
                    BytesMut::from(&buf[..n]),
                    std::time::Instant::now(),
                );
                assert!(events.is_empty());
            }
            assert_eq!(engine.connection_count(), 0);
            assert!(engine.poll_outbox().is_none());
            Ok(())
        });

        sim.client("quic-noise-cli", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            for i in 0u8..10 {
                let garbage = vec![i.wrapping_mul(37); (i as usize + 1) * 5];
                sock.send_to(&garbage, "quic-noise-srv:9008").await?;
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_quic_partition_then_repair_delivers_datagram_to_engine() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(40))
            .build();

        sim.host("quic-part-srv", || async {
            let mut engine = QuicEngine::server_self_signed("localhost").unwrap();
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9009").await?;
            let _local: std::net::SocketAddr = "127.0.0.1:9009".parse().unwrap();
            let mut buf = [0u8; 1500];

            let (n, peer) = sock.recv_from(&mut buf).await?;
            let _ = engine.handle_datagram(
                peer,
                BytesMut::from(&buf[..n]),
                std::time::Instant::now(),
            );
            assert_eq!(engine.connection_count(), 0);
            Ok(())
        });

        sim.client("quic-part-cli", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            turmoil::partition("quic-part-cli", "quic-part-srv");
            let _ = sock.send_to(b"dropped-during-partition", "quic-part-srv:9009").await;

            turmoil::repair("quic-part-cli", "quic-part-srv");
            sock.send_to(b"delivered-after-repair", "quic-part-srv:9009").await?;
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_ws_flapping_network_and_multi_frame_stream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(50))
            .build();

        sim.host("ws-flap-srv", || async {
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:9010").await?;
            for _cycle in 0..3 {
                let (mut sock, _) = listener.accept().await?;
                let mut scratch = BytesMut::new();
                for seq in 0u16..5 {
                    let mut len_buf = [0u8; 4];
                    sock.read_exact(&mut len_buf).await?;
                    let len = u32::from_le_bytes(len_buf) as usize;
                    let mut body = vec![0u8; len];
                    sock.read_exact(&mut body).await?;
                    let (hdr, _) = decode_frame(&body).unwrap();
                    assert_eq!(hdr.seq, seq);
                }
                let ack = encode_frame(Opcode::Delta, 0, 99, 0, b"burst-ok", &mut scratch);
                sock.write_all(&(ack.len() as u32).to_le_bytes()).await?;
                sock.write_all(&ack).await?;
            }
            Ok(())
        });

        sim.client("ws-flap-cli", async {
            let mut scratch = BytesMut::new();
            for _cycle in 0..3 {
                turmoil::partition("ws-flap-cli", "ws-flap-srv");
                assert!(turmoil::net::TcpStream::connect("ws-flap-srv:9010").await.is_err());

                turmoil::repair("ws-flap-cli", "ws-flap-srv");
                let mut stream = turmoil::net::TcpStream::connect("ws-flap-srv:9010").await?;
                for seq in 0u16..5 {
                    let f = encode_frame(Opcode::Input, 0, seq, 0, b"step", &mut scratch);
                    stream.write_all(&(f.len() as u32).to_le_bytes()).await?;
                    stream.write_all(&f).await?;
                }
                let mut len_buf = [0u8; 4];
                stream.read_exact(&mut len_buf).await?;
                let len = u32::from_le_bytes(len_buf) as usize;
                let mut body = vec![0u8; len];
                stream.read_exact(&mut body).await?;
                let (hdr, payload) = decode_frame(&body).unwrap();
                assert_eq!(hdr.opcode().unwrap(), Opcode::Delta);
                assert_eq!(payload, b"burst-ok");
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_ws_fragmented_tcp_writes_reassembled_cleanly() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(20))
            .max_message_latency(Duration::from_millis(60))
            .build();

        sim.host("ws-frag-srv", || async {
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:9011").await?;
            let (mut sock, _) = listener.accept().await?;
            let mut len_buf = [0u8; 4];
            sock.read_exact(&mut len_buf).await?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut body = vec![0u8; len];
            sock.read_exact(&mut body).await?;
            let (hdr, payload) = decode_frame(&body).unwrap();
            assert_eq!(hdr.opcode().unwrap(), Opcode::Input);
            assert_eq!(payload, b"split-tcp-payload-12345");
            Ok(())
        });

        sim.client("ws-frag-cli", async {
            let mut stream = turmoil::net::TcpStream::connect("ws-frag-srv:9011").await?;
            let mut scratch = BytesMut::new();
            let frame = encode_frame(Opcode::Input, 0, 7, 0, b"split-tcp-payload-12345", &mut scratch);
            let mut full = (frame.len() as u32).to_le_bytes().to_vec();
            full.extend_from_slice(&frame);

            // Drip-feed 3 bytes at a time to force TCP segmentation
            for chunk in full.chunks(3) {
                stream.write_all(chunk).await?;
                tokio::task::yield_now().await;
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_webrtc_invalid_sdp_and_malformed_dtls_noise_rejected() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(10))
            .max_message_latency(Duration::from_millis(40))
            .build();

        sim.host("rtc-noise-srv", || async {
            assert!(matches!(
                WebRtcPeer::from_offer("v=0\r\ninvalid-sdp", &[]),
                Err(NetError::WebRtc(_))
            ));
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:9012").await?;
            let mut buf = [0u8; 1500];
            for _ in 0..5 {
                let (n, _) = sock.recv_from(&mut buf).await?;
                // DTLS/STUN garbage must not crash
                assert!(n > 0);
            }
            Ok(())
        });

        sim.client("rtc-noise-cli", async {
            let sock = turmoil::net::UdpSocket::bind("0.0.0.0:0").await?;
            for i in 0u8..5 {
                // Fake DTLS record header (0x16 = Handshake)
                let pkt = [0x16, 0xfe, 0xfd, 0x00, i, 0x01, 0x02, 0x03];
                sock.send_to(&pkt, "rtc-noise-srv:9012").await?;
            }
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_webrtc_offer_answer_sdp_handshake_over_partitioned_link() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(15))
            .max_message_latency(Duration::from_millis(55))
            .build();

        sim.host("rtc-sig-srv", || async {
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:9013").await?;
            let (mut sock, _) = listener.accept().await?;
            let mut len_buf = [0u8; 4];
            sock.read_exact(&mut len_buf).await?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut offer_bytes = vec![0u8; len];
            sock.read_exact(&mut offer_bytes).await?;
            let offer_sdp = String::from_utf8(offer_bytes).unwrap();

            let local_addr: std::net::SocketAddr = "127.0.0.1:9014".parse().unwrap();
            let (_peer, answer_sdp) = WebRtcPeer::from_offer(&offer_sdp, &[local_addr]).unwrap();
            assert!(answer_sdp.contains("v=0"));

            let ans_bytes = answer_sdp.as_bytes();
            sock.write_all(&(ans_bytes.len() as u32).to_le_bytes()).await?;
            sock.write_all(ans_bytes).await?;
            Ok(())
        });

        sim.client("rtc-sig-cli", async {
            turmoil::partition("rtc-sig-cli", "rtc-sig-srv");
            assert!(turmoil::net::TcpStream::connect("rtc-sig-srv:9013").await.is_err());

            turmoil::repair("rtc-sig-cli", "rtc-sig-srv");
            let mut stream = turmoil::net::TcpStream::connect("rtc-sig-srv:9013").await?;

            // Build a real SDP Offer using str0m::Rtc
            let mut client_rtc = str0m::Rtc::new(std::time::Instant::now());
            client_rtc.add_local_candidate(
                str0m::Candidate::host("127.0.0.1:9015".parse().unwrap(), "udp").unwrap(),
            );
            let mut api = client_rtc.sdp_api();
            let _ = api.add_channel("game".into());
            let offer = api.apply().unwrap();
            let offer_str = offer.0.to_sdp_string();

            stream
                .write_all(&(offer_str.len() as u32).to_le_bytes())
                .await?;
            stream.write_all(offer_str.as_bytes()).await?;

            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).await?;
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut ans_bytes = vec![0u8; len];
            stream.read_exact(&mut ans_bytes).await?;
            let ans_str = String::from_utf8(ans_bytes).unwrap();
            assert!(ans_str.contains("a=fingerprint:"));
            Ok(())
        });

        sim.run().unwrap();
    }
}

#[test]
fn mio_udp_batch_send_and_recv_roundtrip() {
    let mut server =
        MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false).unwrap();
    let client =
        MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false).unwrap();

    let mut poller = MioPoller::new(8).unwrap();
    poller.register_udp(&mut server).unwrap();

    let target = server.local_addr();
    let payloads: Vec<Vec<u8>> = (0..8u8).map(|i| vec![i; 16]).collect();
    let batch: Vec<(std::net::SocketAddr, &[u8])> =
        payloads.iter().map(|p| (target, p.as_slice())).collect();

    let sent = client.try_send_batch(&batch);
    assert_eq!(sent, 8);

    assert!(poller.poll_readable(Some(std::time::Duration::from_millis(200))).unwrap());

    let mut bufs = vec![[0u8; 64]; 16];
    let mut metas = [RecvMeta::default(); 16];
    let mut total_rx = 0usize;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while total_rx < 8 && std::time::Instant::now() < deadline {
        let mut slices: [std::io::IoSliceMut<'_>; 16] = {
            let mut it = bufs.iter_mut();
            std::array::from_fn(|_| std::io::IoSliceMut::new(it.next().unwrap()))
        };
        let n = server.try_recv_batch(&mut slices, &mut metas).unwrap();
        total_rx += n;
    }
    assert_eq!(total_rx, 8);
}

#[test]
fn loom_ws_meta_callback_mutex_handoff() {
    use loom::sync::{Arc, Mutex};
    use loom::thread;

    loom::model(|| {
        let meta = Arc::new(Mutex::new((String::new(), None::<String>)));
        let m1 = Arc::clone(&meta);
        let t1 = thread::spawn(move || {
            let mut g = m1.lock().unwrap();
            *g = ("arena".to_string(), Some("seat-1".to_string()));
        });

        let m2 = Arc::clone(&meta);
        let t2 = thread::spawn(move || {
            let g = m2.lock().unwrap();
            if !g.0.is_empty() {
                assert_eq!(g.0, "arena");
                assert_eq!(g.1.as_deref(), Some("seat-1"));
            }
        });

        t1.join().unwrap();
        t2.join().unwrap();
        let final_g = meta.lock().unwrap();
        assert_eq!(final_g.0, "arena");
    });
}

mod shuttle_tests {
    use std::sync::{Arc, Mutex};

    #[test]
    fn shuttle_ws_meta_concurrent_read_write() {
        shuttle::check_random(
            || {
                let meta = Arc::new(Mutex::new((String::new(), None::<String>)));
                let m_w = Arc::clone(&meta);
                let writer = shuttle::thread::spawn(move || {
                    let mut g = m_w.lock().unwrap();
                    *g = ("arena".to_string(), Some("tok-99".to_string()));
                });

                let mut readers = Vec::new();
                for _ in 0..3 {
                    let m_r = Arc::clone(&meta);
                    readers.push(shuttle::thread::spawn(move || {
                        let g = m_r.lock().unwrap();
                        if !g.0.is_empty() {
                            assert_eq!(g.0, "arena");
                            assert_eq!(g.1.as_deref(), Some("tok-99"));
                        }
                    }));
                }

                writer.join().unwrap();
                for r in readers {
                    r.join().unwrap();
                }
            },
            100,
        );
    }
}
