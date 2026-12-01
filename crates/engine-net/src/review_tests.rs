//! Regression tests for review findings in the transport layer.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use quinn_proto::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn_proto::{
    ClientConfig, Connection, ConnectionHandle, DatagramEvent, Dir, Endpoint, EndpointConfig,
    Event, ServerConfig, StreamEvent,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::{QuicEngine, QuicEvent, WebRtcPeer};

/// A real `quinn-proto` client wired to the server engine through memory.
struct Pair {
    server: QuicEngine,
    endpoint: Endpoint,
    conn: Connection,
    handle: ConnectionHandle,
    client_addr: SocketAddr,
    server_addr: SocketAddr,
    now: Instant,
    server_events: Vec<QuicEvent>,
    received: Vec<Vec<u8>>,
    lost: bool,
}

impl Pair {
    fn connect() -> Self {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert_der = CertificateDer::from(cert.cert);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
        let provider = Arc::new(rustls::crypto::ring::default_provider());

        let mut server_tls = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key)
            .unwrap();
        server_tls.alpn_protocols = vec![b"cyg-game".to_vec()];
        let server_cfg = ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(server_tls).unwrap(),
        ));

        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let mut client_tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client_tls.alpn_protocols = vec![b"cyg-game".to_vec()];
        let client_cfg =
            ClientConfig::new(Arc::new(QuicClientConfig::try_from(client_tls).unwrap()));

        let client_addr: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let server_addr: SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let mut endpoint = Endpoint::new(Arc::new(EndpointConfig::default()), None, false, None);
        let now = Instant::now();
        let (handle, conn) = endpoint
            .connect(now, client_cfg, server_addr, "localhost")
            .unwrap();
        Self {
            server: QuicEngine::server(EndpointConfig::default(), server_cfg),
            endpoint,
            conn,
            handle,
            client_addr,
            server_addr,
            now,
            server_events: Vec::new(),
            received: Vec::new(),
            lost: false,
        }
    }

    /// Advance both sides by `steps` milliseconds.
    fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            self.now += Duration::from_millis(1);
            if self.conn.poll_timeout().is_some_and(|t| t <= self.now) {
                self.conn.handle_timeout(self.now);
            }
            let mut buf = Vec::new();
            while let Some(transmit) = self.conn.poll_transmit(self.now, 1, &mut buf) {
                let data = BytesMut::from(&buf[..transmit.size]);
                let events = self
                    .server
                    .handle_datagram(self.client_addr, data, self.now);
                self.server_events.extend(events);
                buf.clear();
            }
            let events = self.server.tick(self.now);
            self.server_events.extend(events);
            while let Some((_, bytes)) = self.server.poll_outbox() {
                let mut reply = Vec::new();
                if let Some(DatagramEvent::ConnectionEvent(_, ev)) = self.endpoint.handle(
                    self.now,
                    self.server_addr,
                    None,
                    None,
                    BytesMut::from(&bytes[..]),
                    &mut reply,
                ) {
                    self.conn.handle_event(ev);
                }
            }
            while let Some(ev) = self.conn.poll_endpoint_events() {
                if let Some(ev) = self.endpoint.handle_event(self.handle, ev) {
                    self.conn.handle_event(ev);
                }
            }
            while let Some(ev) = self.conn.poll() {
                match ev {
                    Event::ConnectionLost { .. } => self.lost = true,
                    Event::Stream(StreamEvent::Opened { dir: Dir::Uni }) => {
                        while let Some(id) = self.conn.streams().accept(Dir::Uni) {
                            let mut data = Vec::new();
                            let mut stream = self.conn.recv_stream(id);
                            let mut chunks = stream.read(true).unwrap();
                            while let Ok(Some(chunk)) = chunks.next(usize::MAX) {
                                data.extend_from_slice(&chunk.bytes);
                            }
                            let _ = chunks.finalize();
                            self.received.push(data);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn server_handle(&self) -> ConnectionHandle {
        self.server_events
            .iter()
            .find_map(|e| match e {
                QuicEvent::Connected(handle) => Some(*handle),
                _ => None,
            })
            .expect("connected")
    }
}

#[test]
fn quic_handshake_streams_and_close_work() {
    let mut pair = Pair::connect();
    pair.run(200);
    let connected = pair
        .server_events
        .iter()
        .filter(|e| matches!(e, QuicEvent::Connected(_)))
        .count();
    assert_eq!(connected, 1);

    // Client-initiated stream reaches the server.
    let id = pair.conn.streams().open(Dir::Uni).unwrap();
    pair.conn.send_stream(id).write(b"from client").unwrap();
    pair.conn.send_stream(id).finish().unwrap();
    pair.run(200);
    assert!(pair.server_events.iter().any(|e| matches!(
        e,
        QuicEvent::StreamData { bytes, .. } if &bytes[..] == b"from client"
    )));

    // Server output is flushed without waiting for more client traffic.
    let handle = pair.server_handle();
    pair.server
        .send_reliable_stream(handle, b"from server")
        .unwrap();
    pair.run(200);
    assert_eq!(pair.received, [b"from server".to_vec()]);

    pair.server.close(handle, pair.now);
    pair.run(5_000);
    assert!(pair.lost, "client was not told");
    assert_eq!(pair.server.connection_count(), 0, "connection state leaked");
}

#[test]
fn quic_message_split_across_packets_is_delivered_once() {
    let mut pair = Pair::connect();
    pair.run(200);
    let message: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    let id = pair.conn.streams().open(Dir::Uni).unwrap();
    let mut sent = 0;
    while sent < message.len() {
        sent += pair.conn.send_stream(id).write(&message[sent..]).unwrap_or(0);
        pair.run(5);
    }
    pair.conn.send_stream(id).finish().unwrap();
    pair.run(500);
    let got: Vec<&Bytes> = pair
        .server_events
        .iter()
        .filter_map(|e| match e {
            QuicEvent::StreamData { bytes, .. } => Some(bytes),
            _ => None,
        })
        .collect();
    assert_eq!(got.len(), 1);
    assert_eq!(&got[0][..], message.as_slice());
}

#[test]
fn webrtc_answer_on_wildcard_bind_reports_candidates() {
    let offer = {
        let mut rtc = str0m::Rtc::builder().build(Instant::now());
        let mut api = rtc.sdp_api();
        api.add_channel("reliable".into());
        api.apply().expect("offer").0.to_sdp_string()
    };
    let loopback: SocketAddr = "127.0.0.1:9999".parse().unwrap();
    let (_, answer) = WebRtcPeer::from_offer(&offer, &[loopback]).unwrap();
    assert!(answer.contains("a=candidate"), "loopback candidate");
    let wildcard: SocketAddr = "0.0.0.0:9999".parse().unwrap();
    let (_, answer) = WebRtcPeer::from_offer(&offer, &[wildcard]).unwrap();
    assert!(answer.contains("a=candidate"), "no usable candidate:\n{answer}");
}

#[test]
fn quic_probe_remote_addr_datagram_and_max_stream_bounds() {
    let mut pair = Pair::connect();
    pair.run(200);

    let h = pair.server_handle();
    assert_eq!(pair.server.connection_count(), 1);
    assert!(pair.server.remote_address(h).is_some());
    assert!(pair.server.probe(h).is_some());
    pair.run(20);

    // Client -> Server datagram & Server -> Client datagram
    pair.conn.datagrams().send(Bytes::from_static(b"c2s"), true).unwrap();
    pair.server.send_datagram(h, Bytes::from_static(b"s2c")).unwrap();
    pair.run(30);

    assert!(pair.server_events.iter().any(|e| matches!(
        e,
        QuicEvent::Datagram { bytes, .. } if bytes.as_ref() == b"c2s"
    )));
    assert_eq!(pair.conn.datagrams().recv(), Some(Bytes::from_static(b"s2c")));

    // Exact QUIC_MAX_STREAM_MESSAGE is accepted; +1 is rejected
    let max_len = engine_constants::net::QUIC_MAX_STREAM_MESSAGE;
    let exact = vec![0xABu8; max_len];
    let id_ok = pair.conn.streams().open(Dir::Uni).unwrap();
    let mut sent = 0;
    while sent < exact.len() {
        sent += pair.conn.send_stream(id_ok).write(&exact[sent..]).unwrap_or(0);
        pair.run(2);
    }
    pair.conn.send_stream(id_ok).finish().unwrap();
    pair.run(400);
    assert!(pair.server_events.iter().any(|e| matches!(
        e,
        QuicEvent::StreamData { bytes, .. } if bytes.len() == max_len
    )));

    pair.server_events.clear();
    let too_big = vec![0xCDu8; max_len + 1];
    let id_bad = pair.conn.streams().open(Dir::Uni).unwrap();
    let mut sent_bad = 0;
    while sent_bad < too_big.len() {
        sent_bad += pair.conn.send_stream(id_bad).write(&too_big[sent_bad..]).unwrap_or(0);
        pair.run(2);
    }
    let _ = pair.conn.send_stream(id_bad).finish();
    pair.run(400);
    assert!(!pair.server_events.iter().any(|e| matches!(e, QuicEvent::StreamData { .. })));

    pair.server.close(h, Instant::now());
    pair.run(50);
    assert!(pair.lost);
}

#[test]
fn udp_transport_and_poller_roundtrip_batch_gso_and_deregister() {
    use crate::udp::{MioPoller, MioUdpTransport, UDP_TOKEN};
    use quinn_udp::RecvMeta;
    use std::io::IoSliceMut;

    let a = MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 0, 0, false).unwrap();
    let mut b = MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 4096, 4096, false).unwrap();

    let mut buf = [0u8; 64];
    assert_eq!(b.try_recv_from(&mut buf).unwrap(), None);
    let mut io_buf = [0u8; 64];
    let mut iovs = [IoSliceMut::new(&mut io_buf)];
    let mut meta = [RecvMeta::default()];
    assert_eq!(b.try_recv_batch(&mut iovs, &mut meta).unwrap(), 0);

    let mut poller = MioPoller::new(16).unwrap();
    poller.register_udp(&mut b).unwrap();

    assert_eq!(a.try_send_to(b.local_addr(), b"ping").unwrap(), Some(4));
    assert!(poller.poll_readable(Some(Duration::from_millis(100))).unwrap());

    let (n, from) = b.try_recv_from(&mut buf).unwrap().unwrap();
    assert_eq!(&buf[..n], b"ping");
    assert_eq!(from, a.local_addr());

    // Edge-triggered mio: send another packet to trigger poll_tokens
    assert_eq!(a.try_send_to(b.local_addr(), b"tok").unwrap(), Some(3));
    let mut saw_udp = false;
    poller
        .poll_tokens(Some(Duration::from_millis(100)), |tok, readable, _| {
            if tok == UDP_TOKEN && readable {
                saw_udp = true;
            }
        })
        .unwrap();
    assert!(saw_udp);
    assert_eq!(b.try_recv_from(&mut buf).unwrap().unwrap().0, 3);

    // GSO & batch send
    assert!(a.try_send_gso(b.local_addr(), b"gso-ok", None).unwrap());
    let mut recv_buf = [0u8; 64];
    let mut recv_iovs = [IoSliceMut::new(&mut recv_buf)];
    let mut recv_meta = [RecvMeta::default()];
    assert!(b.try_recv_batch(&mut recv_iovs, &mut recv_meta).unwrap() >= 1);

    assert_eq!(a.try_send_batch(&[(b.local_addr(), b"b1"), (b.local_addr(), b"b2")]), 2);
    // Drain batch
    while b.try_recv_from(&mut buf).unwrap().is_some() {}

    // Deregister stops readiness events
    poller.deregister_source(b.socket_mut()).unwrap();
    assert_eq!(a.try_send_to(b.local_addr(), b"after-dereg").unwrap(), Some(11));
    assert!(!poller.poll_readable(Some(Duration::from_millis(10))).unwrap());
}

#[test]
fn webrtc_peer_rejects_bad_candidate_non_stun_and_unopened_send() {
    let offer = {
        let mut rtc = str0m::Rtc::builder().build(Instant::now());
        let mut api = rtc.sdp_api();
        api.add_channel("reliable".into());
        api.apply().expect("offer").0.to_sdp_string()
    };
    let loopback: SocketAddr = "127.0.0.1:9999".parse().unwrap();
    let (mut peer, _) = WebRtcPeer::from_offer(&offer, &[loopback]).unwrap();

    assert!(peer.add_remote_candidate("not-valid").is_err());
    peer.add_remote_candidate("candidate:1 1 UDP 2130706431 127.0.0.1 9999 typ host")
        .unwrap();
    assert!(!peer
        .accepts_and_handle(loopback, loopback, b"garbage-not-stun", Instant::now())
        .unwrap());
    assert!(!peer.send_data(true, b"hello").unwrap());
    peer.handle_timeout(Instant::now()).unwrap();
}

#[test]
fn ws_mio_handshake_frames_probe_and_close_roundtrip() {
    use crate::ws_mio::{MioWsConn, MioWsListener};
    use tungstenite::Message;
    use tungstenite::protocol::CloseFrame;
    use tungstenite::protocol::frame::coding::CloseCode;

    let listener = MioWsListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr();
    assert!(listener.try_accept().unwrap().is_none());

    let client = std::thread::spawn(move || {
        let url = format!("ws://{addr}/ws/arena?seatToken=tok9");
        let (mut ws, _) = tungstenite::connect(url).unwrap();
        assert_eq!(ws.read().unwrap(), Message::Binary(Bytes::from_static(b"srv")));
        ws.send(Message::Binary(Bytes::from_static(b"cli"))).unwrap();

        // Expect Ping(42) and reply with Pong(42)
        let ping = ws.read().unwrap();
        let Message::Ping(payload) = ping else {
            panic!("expected Ping, got {ping:?}");
        };
        assert_eq!(payload.as_ref(), &42u64.to_le_bytes());
        ws.send(Message::Pong(payload)).unwrap();

        ws.close(Some(CloseFrame {
            code: CloseCode::from(4001),
            reason: "bye".into(),
        }))
        .unwrap();
        let _ = ws.flush();
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    let (stream, _) = loop {
        if let Some(accepted) = listener.try_accept().unwrap() {
            break accepted;
        }
        assert!(Instant::now() < deadline, "accept timeout");
        std::thread::sleep(Duration::from_millis(2));
    };

    let mut conn = MioWsConn::accept(stream);
    assert!(conn.stream_mut().is_some());
    assert!(!conn.is_closed());
    assert!(!conn.has_pending_write());

    while !conn.poll_handshake() {
        assert!(Instant::now() < deadline, "handshake timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(conn.is_ready());
    assert!(conn.stream_mut().is_some());
    assert_eq!(conn.room_and_token(), ("arena".into(), Some("tok9".into())));

    assert!(conn.send_binary(Bytes::from_static(b"srv")));
    conn.flush();
    assert!(!conn.has_pending_write());

    let mut got_cli = false;
    while !got_cli && Instant::now() < deadline {
        conn.drain_messages_with(|msg| {
            if msg.as_ref() == b"cli" {
                got_cli = true;
            }
        });
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(got_cli);
    assert!(conn.take_activity());
    assert!(!conn.take_activity());

    assert!(!conn.is_probing());
    conn.probe(42);
    assert!(conn.is_probing());

    while !conn.is_closed() && Instant::now() < deadline {
        conn.drain_messages_with(|_| {});
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!conn.is_probing());
    assert!(conn.take_probe_reply());
    assert!(!conn.take_probe_reply());
    assert!(conn.is_closed());
    assert_eq!(conn.peer_close_code(), Some(4001));
    assert!(!conn.has_pending_write());

    client.join().unwrap();
}

fn data_channel_offer() -> String {
    let mut rtc = str0m::Rtc::builder().build(Instant::now());
    let mut api = rtc.sdp_api();
    api.add_channel("reliable".into());
    api.apply().expect("offer").0.to_sdp_string()
}

#[test]
fn announced_candidates_adds_public_ip_with_bound_port() {
    use crate::webrtc::announced_candidates;
    let bound: SocketAddr = "172.16.0.4:7777".parse().unwrap();
    let public: std::net::IpAddr = "172.198.56.113".parse().unwrap();
    assert_eq!(announced_candidates(bound, None), vec![bound]);
    assert_eq!(
        announced_candidates(bound, Some(public)),
        vec![bound, SocketAddr::new(public, 7777)]
    );
    // Announcing the bound IP itself does not duplicate it.
    assert_eq!(announced_candidates(bound, Some(bound.ip())), vec![bound]);
}

#[test]
fn webrtc_answer_contains_public_ip_candidate_only_when_set() {
    use crate::webrtc::announced_candidates;
    let offer = data_channel_offer();
    let bound: SocketAddr = "172.16.0.4:7777".parse().unwrap();
    let public: std::net::IpAddr = "172.198.56.113".parse().unwrap();

    let (_, answer) =
        WebRtcPeer::from_offer(&offer, &announced_candidates(bound, Some(public))).unwrap();
    assert!(answer.contains("172.198.56.113 7777"), "public candidate missing:\n{answer}");
    assert!(answer.contains("172.16.0.4 7777"), "local candidate missing:\n{answer}");

    let (_, answer) = WebRtcPeer::from_offer(&offer, &announced_candidates(bound, None)).unwrap();
    assert!(!answer.contains("172.198.56.113"), "unexpected public candidate:\n{answer}");
    assert!(answer.contains("172.16.0.4 7777"));
}
