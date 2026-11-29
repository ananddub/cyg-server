//! Full game-flow sessions over the datagram transports the client SDKs use:
//! QUIC and WebRTC data channels join with a seat token, receive the JOINED
//! state, exchange room traffic, and leave. The WebSocket, plain-UDP and
//! encrypted-UDP lifecycles are covered by `ws_session_tests` and
//! `udp_session_tests`; this module pins the remaining two transports.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use engine_config::GameConfig;
use engine_webrtc_protocol::{Opcode, decode_frame, encode_frame};
use quinn_proto::crypto::rustls::QuicClientConfig;
use quinn_proto::{ClientConfig, DatagramEvent, Dir, Endpoint, EndpointConfig, Event, StreamEvent};
use str0m::change::SdpAnswer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, Rtc};

use crate::net::{PumpOptions, WebRtcControl};
use crate::review_tests::{ECHO_WAT, Server};
use crate::udp_session_tests::options;

/// Frequent probes so the session ticks reach us quickly.
fn flow_options() -> PumpOptions {
    PumpOptions {
        rtt_probe_ms: 100,
        ..options()
    }
}

/// The QUIC endpoint accepts any certificate: the server identifies itself with
/// a self-signed one (`QuicEngine::server_self_signed`).
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0
            .signature_verification_algorithms
            .supported_schemes()
            .to_vec()
    }
}

/// A raw QUIC game client: joins by seat token, reads one frame per uni
/// stream (the server opens a stream per reliable frame), decodes deltas.
struct QuicFlow {
    socket: UdpSocket,
    endpoint: Endpoint,
    handle: quinn_proto::ConnectionHandle,
    conn: quinn_proto::Connection,
    connected: bool,
    /// The server closed the connection (expected after an eviction/leave).
    lost: bool,
    streams: Vec<(quinn_proto::StreamId, Vec<u8>)>,
    /// `(opcode, body)` of every complete received frame.
    frames: Vec<(u8, Vec<u8>)>,
}

impl QuicFlow {
    fn connect(server: SocketAddr) -> Self {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"cyg-game".to_vec()];
        let config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).unwrap()));
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let mut endpoint = Endpoint::new(Arc::new(EndpointConfig::default()), None, false, None);
        let (handle, conn) = endpoint
            .connect(Instant::now(), config, server, "localhost")
            .unwrap();
        Self {
            socket,
            endpoint,
            handle,
            conn,
            connected: false,
            lost: false,
            streams: Vec::new(),
            frames: Vec::new(),
        }
    }

    fn send_datagram(&mut self, frame: Bytes) {
        let _ = self.conn.datagrams().send(frame, true);
    }

    fn pump(&mut self) {
        let mut buf = [0u8; 2048];
        if let Ok((n, from)) = self.socket.recv_from(&mut buf) {
            let mut reply = Vec::new();
            let datagram = BytesMut::from(&buf[..n]);
            match self
                .endpoint
                .handle(Instant::now(), from, None, None, datagram, &mut reply)
            {
                Some(DatagramEvent::ConnectionEvent(_, event)) => self.conn.handle_event(event),
                Some(DatagramEvent::Response(t)) => {
                    self.socket.send_to(&reply[..t.size], t.destination).unwrap();
                }
                _ => {}
            }
        }
        let now = Instant::now();
        if self.conn.poll_timeout().is_some_and(|t| t <= now) {
            self.conn.handle_timeout(now);
        }
        while let Some(event) = self.conn.poll_endpoint_events() {
            if let Some(event) = self.endpoint.handle_event(self.handle, event) {
                self.conn.handle_event(event);
            }
        }
        while let Some(event) = self.conn.poll() {
            match event {
                Event::Connected => self.connected = true,
                // The server evicts (closes) on a refused Join and after a
                // Leave, so a server-initiated close is part of the flow.
                Event::ConnectionLost { reason } => {
                    assert!(
                        reason.to_string().contains("closed by peer"),
                        "unexpected QUIC loss: {reason}"
                    );
                    self.lost = true;
                }
                Event::Stream(StreamEvent::Opened { dir: Dir::Uni }) => {
                    while let Some(id) = self.conn.streams().accept(Dir::Uni) {
                        self.streams.push((id, Vec::new()));
                    }
                }
                _ => {}
            }
        }
        let (conn, frames) = (&mut self.conn, &mut self.frames);
        self.streams.retain_mut(|(id, data)| {
            let mut stream = conn.recv_stream(*id);
            let Ok(mut chunks) = stream.read(true) else {
                return false;
            };
            loop {
                match chunks.next(usize::MAX) {
                    Ok(Some(chunk)) => data.extend_from_slice(&chunk.bytes),
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
            if let Ok((header, body)) = decode_frame(data) {
                frames.push((header.opcode, body.to_vec()));
                return false; // one reliable frame per stream
            }
            true
        });
        let mut out = Vec::new();
        while let Some(t) = self.conn.poll_transmit(Instant::now(), 1, &mut out) {
            self.socket.send_to(&out[..t.size], t.destination).unwrap();
            out.clear();
        }
    }

    fn pump_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.pump();
        }
    }

    fn wait_until_connected(&mut self) {
        let end = Instant::now() + Duration::from_secs(5);
        while !self.connected {
            assert!(Instant::now() < end, "no QUIC connection");
            self.pump();
        }
    }

    fn saw_joined(&self) -> bool {
        self.frames.iter().any(|(op, body)| *op == Opcode::Delta as u8 && body.first() == Some(&0x07))
    }

    fn saw_echo(&self, payload: &[u8]) -> bool {
        self.frames
            .iter()
            .any(|(op, body)| *op == Opcode::Delta as u8 && body.as_slice() == payload)
    }
}

fn join_frame(token: &str) -> Bytes {
    encode_frame(Opcode::Join, 0, 1, 0, token.as_bytes(), &mut BytesMut::new())
}

fn input_frame(payload: &[u8]) -> Bytes {
    encode_frame(Opcode::Input, 0, 1, 0, payload, &mut BytesMut::new())
}

fn leave_frame() -> Bytes {
    encode_frame(Opcode::Leave, 0, 1, 0, &[], &mut BytesMut::new())
}

#[test]
fn a_quic_session_joins_receives_state_and_leaves() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), flow_options());
    let token = server.ticket("game");

    let mut client = QuicFlow::connect(server.udp);
    client.wait_until_connected();

    // Join with the seat token; the simulation answers with a reliable JOINED.
    client.send_datagram(join_frame(&token));
    let end = Instant::now() + Duration::from_secs(10);
    while !client.saw_joined() {
        assert!(Instant::now() < end, "no JOINED frame over QUIC");
        client.pump();
    }

    // Room traffic: the room echoes every input to everyone.
    client.send_datagram(input_frame(b"quic-hello"));
    let end = Instant::now() + Duration::from_secs(10);
    while !client.saw_echo(b"quic-hello") {
        assert!(Instant::now() < end, "no echo frame over QUIC");
        client.pump();
    }

    // Leaving frees the seat at once.
    client.send_datagram(leave_frame());
    client.pump_for(Duration::from_millis(300));
    let end = Instant::now() + Duration::from_secs(5);
    while server.connected("game") != 0 {
        assert!(Instant::now() < end, "seat not freed after QUIC leave");
        client.pump();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_webrtc_session_joins_receives_state_and_leaves() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), flow_options());
    let token = server.ticket("game");

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let local = socket.local_addr().unwrap();
    let mut rtc = Rtc::builder().build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let channel = api.add_channel("reliable".into());
    let (offer, pending) = api.apply().unwrap();
    let (reply, answer) = oneshot::channel();
    server
        .webrtc
        .send(WebRtcControl::Offer {
            peer_id: "player".into(),
            sdp: offer.to_sdp_string(),
            address: None,
            reply,
        })
        .unwrap();
    let answer = answer.recv().unwrap().unwrap();
    rtc.sdp_api()
        .accept_answer(pending, SdpAnswer::from_sdp_string(&answer).unwrap())
        .unwrap();

    let mut open = false;
    let mut joined = false;
    let mut echoed = false;
    let mut left_cleanly = false;
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut buf = [0u8; 2048];
    let mut phase = Phase::Joining;
    let mut sent_join = false;
    let mut sent_echo = false;
    let mut sent_leave = false;
    while Instant::now() < deadline {
        if phase == Phase::Done {
            break;
        }
        let wake = match rtc.poll_output().unwrap() {
            Output::Transmit(t) => {
                socket.send_to(&t.contents, t.destination).unwrap();
                continue;
            }
            Output::Event(str0m::Event::ChannelOpen(..)) => {
                open = true;
                continue;
            }
            Output::Event(str0m::Event::ChannelData(data)) => {
                if let Ok((header, body)) = decode_frame(&data.data) {
                    if header.opcode == Opcode::Delta as u8 && body.first() == Some(&0x07) {
                        joined = true;
                        phase = Phase::Echoing;
                    } else if header.opcode == Opcode::Delta as u8 && body == b"rtc-hello" {
                        echoed = true;
                        phase = Phase::Leaving;
                    }
                }
                continue;
            }
            Output::Event(_) => continue,
            Output::Timeout(at) => at,
        };
        if open {
            match phase {
                Phase::Joining => {
                    if !sent_join {
                        sent_join = true;
                        rtc.channel(channel).unwrap().write(true, &join_frame(&token)).unwrap();
                    }
                }
                Phase::Echoing => {
                    if !sent_echo {
                        sent_echo = true;
                        rtc.channel(channel).unwrap().write(true, &input_frame(b"rtc-hello")).unwrap();
                    }
                }
                Phase::Leaving => {
                    if !sent_leave {
                        sent_leave = true;
                        rtc.channel(channel).unwrap().write(true, &leave_frame()).unwrap();
                    }
                    phase = Phase::WaitingLeave;
                }
                Phase::WaitingLeave => {
                    if server.connected("game") == 0 {
                        left_cleanly = true;
                        phase = Phase::Done;
                    }
                }
                Phase::Done => break,
            }
        }
        let wait = wake
            .saturating_duration_since(Instant::now())
            .clamp(Duration::from_millis(1), Duration::from_millis(20));
        socket.set_read_timeout(Some(wait)).unwrap();
        let input = match socket.recv_from(&mut buf) {
            Ok((n, from)) => match Receive::new(Protocol::Udp, from, local, &buf[..n]) {
                Ok(received) => Input::Receive(Instant::now(), received),
                Err(_) => Input::Timeout(Instant::now()),
            },
            Err(_) => Input::Timeout(Instant::now()),
        };
        rtc.handle_input(input).unwrap();
    }

    assert!(open, "data channel never opened");
    assert!(joined, "no JOINED frame over the WebRTC channel");
    assert!(echoed, "no echo frame over the WebRTC channel");
    assert!(left_cleanly, "seat not freed after WebRTC leave");
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Joining,
    Echoing,
    Leaving,
    WaitingLeave,
    Done,
}
