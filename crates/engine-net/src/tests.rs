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

#[tokio::test]
async fn udp_transport_loopback_protocol_roundtrip() {
    let server = UdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536).unwrap();
    let client = UdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536).unwrap();

    let mut scratch = BytesMut::new();
    let pkt = encode_frame(Opcode::Input, 0, 7, 100, b"wsad", &mut scratch);

    client.send_to(server.local_addr(), &pkt).await.unwrap();

    let mut buf = [0u8; MAX_FRAME];
    let (n, from_addr) = server.recv_from(&mut buf).await.unwrap();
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
