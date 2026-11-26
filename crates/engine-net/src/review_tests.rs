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
