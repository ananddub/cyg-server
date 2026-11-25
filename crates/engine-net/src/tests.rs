use super::*;
use bytes::BytesMut;
use engine_config::Lane;
use engine_webrtc_protocol::{MAX_FRAME, Opcode, decode_frame, encode_frame};
use std::net::SocketAddr;

#[tokio::test]
async fn peer_registry_upsert_lookup_and_idle_prune() {
    let reg = PeerRegistry::new();
    let addr1: SocketAddr = "127.0.0.1:40001".parse().unwrap();
    let addr2: SocketAddr = "127.0.0.1:40002".parse().unwrap();

    reg.upsert("p1".into(), addr1, Lane::Udp, 1_000).await;
    reg.upsert("p2".into(), addr2, Lane::WebRtc, 5_000).await;

    assert_eq!(reg.len(), 2);
    assert_eq!(reg.get_by_addr(&addr1).await.unwrap(), "p1");
    assert_eq!(reg.get("p2").await.unwrap().lane, Lane::WebRtc);

    // Prune at t = 6_000 with idle_ms = 3_000 -> p1 (last seen 1_000) pruned, p2 kept
    let pruned = reg.prune_idle(6_000, 3_000).await;
    assert_eq!(pruned, vec!["p1"]);
    assert_eq!(reg.len(), 1);
    assert!(reg.get_by_addr(&addr1).await.is_none());
}

#[test]
fn mio_udp_transport_reuseport_and_protocol_roundtrip() {
    let mut server = MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true).unwrap();
    let client = MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false).unwrap();

    let mut poller = MioPoller::new(16).unwrap();
    poller.register_udp(&mut server).unwrap();

    let mut scratch = BytesMut::new();
    let pkt = encode_frame(Opcode::Input, 0, 7, 100, b"wsad", &mut scratch);

    client.try_send_to(server.local_addr(), &pkt).unwrap();
    assert!(poller.poll_readable(Some(std::time::Duration::from_millis(200))).unwrap());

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

#[tokio::test]
async fn websocket_binary_lane_roundtrip() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut peer = WsPeer::accept(tcp).await.unwrap();
        let msg = peer.recv_binary().await.unwrap().unwrap();
        assert_eq!(&msg[..], b"hello-ws");
        peer.send_binary(bytes::Bytes::from_static(b"ack-ws"))
            .await
            .unwrap();
    });

    let (ws_stream, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
        .await
        .unwrap();
    let mut client = WsPeer::from_stream(ws_stream);
    client
        .send_binary(bytes::Bytes::from_static(b"hello-ws"))
        .await
        .unwrap();
    let reply = client.recv_binary().await.unwrap().unwrap();
    assert_eq!(&reply[..], b"ack-ws");

    server_task.await.unwrap();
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
