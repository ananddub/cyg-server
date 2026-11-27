//! Round trips as the room sees them, on every transport: what lag compensation
//! rewinds by.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use cyg_client::interpolation::FieldRule;
use cyg_client::{ClientEvent, ClientState};
use engine_config::GameConfig;
use engine_webrtc_protocol::{Opcode, decode_frame, encode_frame};
use quinn_proto::crypto::rustls::QuicClientConfig;
use quinn_proto::{ClientConfig, DatagramEvent, Dir, Endpoint, EndpointConfig, Event, StreamEvent};
use str0m::change::SdpAnswer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, Rtc};

use crate::net::state::RttFilter;
use crate::net::{PumpOptions, WebRtcControl};
use crate::review_tests::{CONTROL_WAT, Server};
use crate::udp_session_tests::{CLIENT_BEAT, Player, message, options, policy};
use crate::ws_session_tests::{LAG_WAT, ask_lag, lag_reply, slow_link};

/// Frequent samples, so that tests need not run for long.
fn sampling() -> PumpOptions {
    PumpOptions {
        rtt_probe_ms: 100,
        ..options()
    }
}

fn lag_server(options: PumpOptions) -> Server {
    let mut config = GameConfig::default();
    config.features.rewind = true;
    Server::start(config, Some(LAG_WAT), options)
}

fn player(server: &Server, join: impl Fn(&mut ClientState, &str)) -> Player {
    let token = server.ticket("den");
    let mut client = ClientState::new();
    join(&mut client, &token);
    Player {
        client,
        events: Vec::new(),
    }
}

fn udp_player(server: &Server, address: SocketAddr) -> Player {
    player(server, |client, token| {
        client
            .join_udp(&address.to_string(), token, policy(), CLIENT_BEAT)
            .unwrap();
    })
}

fn ws_player(server: &Server) -> Player {
    player(server, |client, token| {
        let url = format!("ws://{}/ws/den?seatToken={token}", server.ws);
        client.join_ws(&url, policy(), CLIENT_BEAT).unwrap();
    })
}

/// Run like a game that only polls every 60 ms, asking for the round trip now
/// and then. Returns the middle answer: an answer is the best of a few samples,
/// each late by a random part of a frame.
fn slow_frames(mut player: Player) -> f32 {
    player.player_id();
    let frame = Duration::from_millis(60);
    let play = |player: &mut Player, time: Duration| {
        let end = Instant::now() + time;
        while Instant::now() < end {
            player.client.poll_net();
            std::thread::sleep(frame);
        }
    };
    play(&mut player, Duration::from_millis(1_500));
    let mut answers = Vec::new();
    for _ in 0..5 {
        play(&mut player, Duration::from_millis(900));
        answers.push(ask_lag(&mut player).2);
    }
    answers.sort_by(f32::total_cmp);
    answers[2]
}

#[test]
fn a_slow_frame_rate_hardly_adds_to_a_websocket_round_trip() {
    let server = lag_server(sampling());
    let rtt = slow_frames(ws_player(&server));
    assert!(rtt > 0.0 && rtt < 20.0, "round trip {rtt} ms");
}

#[test]
fn a_slow_frame_rate_hardly_adds_to_a_udp_round_trip() {
    let server = lag_server(sampling());
    let rtt = slow_frames(udp_player(&server, server.udp));
    assert!(rtt > 0.0 && rtt < 20.0, "round trip {rtt} ms");
}

/// A UDP relay delivering everything late, by an amount that can be changed.
pub(crate) fn slow_udp(server: SocketAddr, delay_ms: Arc<AtomicU64>) -> SocketAddr {
    let front = UdpSocket::bind("127.0.0.1:0").unwrap();
    let up = UdpSocket::bind("127.0.0.1:0").unwrap();
    up.connect(server).unwrap();
    for socket in [&front, &up] {
        socket.set_nonblocking(true).unwrap();
    }
    let address = front.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut client = None;
        let mut queue: Vec<(Instant, bool, Vec<u8>)> = Vec::new();
        let mut buf = [0u8; 2048];
        // Gives up once the test has long finished.
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            let late = Instant::now() + Duration::from_millis(delay_ms.load(Ordering::Relaxed));
            while let Ok((n, from)) = front.recv_from(&mut buf) {
                client = Some(from);
                queue.push((late, true, buf[..n].to_vec()));
            }
            while let Ok(n) = up.recv(&mut buf) {
                queue.push((late, false, buf[..n].to_vec()));
            }
            let now = Instant::now();
            queue.retain(|(due, to_server, bytes)| {
                if *due > now {
                    return true;
                }
                if *to_server {
                    let _ = up.send(bytes);
                } else if let Some(client) = client {
                    let _ = front.send_to(bytes, client);
                }
                false
            });
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    address
}

#[test]
fn a_udp_round_trip_is_sampled_even_when_the_room_is_quiet() {
    let server = lag_server(sampling());
    let delay = Arc::new(AtomicU64::new(75));
    let mut player = udp_player(&server, slow_udp(server.udp, delay.clone()));
    player.player_id();
    player.poll_for(Duration::from_millis(1_500));
    let (now, then, rtt) = ask_lag(&mut player);
    assert!((140.0..230.0).contains(&rtt), "round trip {rtt} ms");
    assert!(
        (now - then - rtt * 0.06).abs() <= 2.0,
        "now {now}, rewound {then}, round trip {rtt} ms"
    );

    // The link gets faster while the room sends nothing of its own.
    delay.store(5, Ordering::Relaxed);
    player.poll_for(Duration::from_millis(1_500));
    let rtt = ask_lag(&mut player).2;
    assert!(rtt < 60.0, "round trip {rtt} ms");
}

fn input_frame() -> Bytes {
    encode_frame(Opcode::Input, 0, 1, 0, &[1], &mut BytesMut::new())
}

/// The round trip in a `LAG_WAT` reply, if `packet` is one.
fn reply_rtt(packet: &[u8]) -> Option<f32> {
    let (_, body) = decode_frame(packet).ok()?;
    body.strip_prefix(&[2, 1, 0, b'r']).map(|r| lag_reply(r).2)
}

/// Accepts the server's self-signed certificate.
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
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A real `quinn-proto` client over a socket.
struct QuicClient {
    socket: UdpSocket,
    endpoint: Endpoint,
    handle: quinn_proto::ConnectionHandle,
    conn: quinn_proto::Connection,
    connected: bool,
    /// Server streams still being received.
    streams: Vec<(quinn_proto::StreamId, Vec<u8>)>,
    /// The round trip in each `LAG_WAT` reply.
    replies: Vec<f32>,
}

impl QuicClient {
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
        socket
            .set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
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
            streams: Vec::new(),
            replies: Vec::new(),
        }
    }

    fn send_input(&mut self) {
        let _ = self.conn.datagrams().send(input_frame(), true);
    }

    /// Receive what is there, act on timers and send what is queued.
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
                    self.socket
                        .send_to(&reply[..t.size], t.destination)
                        .unwrap();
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
                Event::ConnectionLost { reason } => panic!("lost: {reason}"),
                Event::Stream(StreamEvent::Opened { dir: Dir::Uni }) => {
                    while let Some(id) = self.conn.streams().accept(Dir::Uni) {
                        self.streams.push((id, Vec::new()));
                    }
                }
                _ => {}
            }
        }
        let (conn, replies) = (&mut self.conn, &mut self.replies);
        self.streams.retain_mut(|(id, data)| {
            let mut stream = conn.recv_stream(*id);
            let Ok(mut chunks) = stream.read(true) else {
                return false;
            };
            let finished = loop {
                match chunks.next(usize::MAX) {
                    Ok(Some(chunk)) => data.extend_from_slice(&chunk.bytes),
                    Ok(None) => break true,
                    Err(_) => break false,
                }
            };
            let _ = chunks.finalize();
            if finished && let Some(rtt) = reply_rtt(data) {
                replies.push(rtt);
            }
            !finished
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
}

/// Send `count` inputs and count the replies.
fn quic_exchange(server: SocketAddr, count: usize) -> (usize, usize) {
    let mut client = QuicClient::connect(server);
    client.wait_until_connected();
    for _ in 0..count {
        client.send_input();
        client.pump_for(Duration::from_millis(20));
    }
    client.pump_for(Duration::from_millis(500));
    (count, client.replies.len())
}

#[test]
fn a_quic_players_round_trip_is_measured() {
    let server = lag_server(PumpOptions {
        require_seat_ticket: false,
        ..sampling()
    });
    let mut client = QuicClient::connect(server.udp);
    client.wait_until_connected();
    client.send_input();
    client.pump_for(Duration::from_millis(1_000));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < end, "no measured reply");
        client.send_input();
        client.pump_for(Duration::from_millis(200));
        if let Some(&rtt) = client.replies.last()
            && rtt > 0.0
        {
            assert!(rtt < 100.0, "round trip {rtt} ms");
            return;
        }
    }
}

#[test]
fn a_webrtc_players_round_trip_is_measured() {
    let server = lag_server(PumpOptions {
        require_seat_ticket: false,
        ..sampling()
    });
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
    let mut asked = Instant::now();
    let mut last = f32::NAN;
    let mut buf = [0u8; 2048];
    let end = Instant::now() + Duration::from_secs(12);
    loop {
        assert!(
            Instant::now() < end,
            "no measured reply (open: {open}, last round trip {last})"
        );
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
                if let Some(rtt) = reply_rtt(&data.data) {
                    last = rtt;
                    if rtt > 0.0 {
                        assert!(rtt < 100.0, "round trip {rtt} ms");
                        return;
                    }
                }
                continue;
            }
            Output::Event(_) => continue,
            Output::Timeout(at) => at,
        };
        if open && asked.elapsed() > Duration::from_millis(200) {
            asked = Instant::now();
            if let Some(mut channel) = rtc.channel(channel) {
                channel.write(true, &input_frame()).unwrap();
                continue;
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
}

/// A target one unit per tick; input byte `d` sets a view delay of `d` x 10 ms.
const DELAY_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_rewind_record" (func $record (param i32 f32 f32 f32)))
      (import "env" "host_rewind_at_rtt"
        (func $rewound (param i32 i32 f32 i32) (result i32)))
      (import "env" "host_set_view_delay" (func $delay (param i32 f32)))
      (memory (export "memory") 2)
      (global $tick (mut i32) (i32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_tick") (param i32 f32)
        (global.set $tick (local.get 0))
        (call $record (i32.const 1) (f32.convert_i32_s (local.get 0))
          (f32.const 0) (f32.const 0)))
      (func (export "on_input") (param i32 i32 i32)
        ;; The last byte of the input is the delay; 255 leaves it alone.
        (local $d i32)
        (local.set $d (i32.load8_u
          (i32.sub (i32.add (local.get 1) (local.get 2)) (i32.const 1))))
        (if (i32.ne (local.get $d) (i32.const 255))
          (then (call $delay (local.get 0)
            (f32.mul (f32.convert_i32_u (local.get $d)) (f32.const 10)))))
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 114))
        (f32.store (i32.const 4) (f32.convert_i32_s (global.get $tick)))
        (drop (call $rewound (i32.const 1) (local.get 0) (f32.const 60) (i32.const 64)))
        (f32.store (i32.const 8) (f32.load (i32.const 64)))
        (f32.store (i32.const 12) (f32.const 0))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 16)))
    )
"#;

/// Ticks the target was rewound when asked with delay byte `delay`.
fn rewound_ticks(player: &mut Player, delay: u8) -> f32 {
    let answered = message("r");
    player.events.retain(|event| !answered(event));
    assert!(player.client.send_msg_net("shot", &[delay]));
    player.until("the reply", message("r"));
    let reply = player.events.iter().find_map(|event| match event {
        ClientEvent::Message { kind, payload } if kind == "r" => Some(lag_reply(payload)),
        _ => None,
    });
    let (now, then, _) = reply.unwrap();
    now - then
}

#[test]
fn the_view_delay_is_added_and_the_rewind_is_capped() {
    let mut config = GameConfig::default();
    config.features.rewind = true;
    config.netcode.rollback.interpolation_ms = 100;
    config.netcode.rollback.max_rewind_ms = 400;
    let server = Server::start(config, Some(DELAY_WAT), sampling());
    let mut player = ws_player(&server);
    player.player_id();
    // Long enough for more history than any rewind below.
    player.poll_for(Duration::from_millis(1_500));

    // Over loopback the round trip is next to nothing: 100 ms is 6 ticks.
    let configured = rewound_ticks(&mut player, 255);
    assert!((5.0..=8.0).contains(&configured), "{configured} ticks");
    // The room's figure for this player replaces the default: 250 ms.
    let chosen = rewound_ticks(&mut player, 25);
    assert!((14.0..=17.0).contains(&chosen), "{chosen} ticks");
    // 2 seconds claimed, 400 ms granted.
    let capped = rewound_ticks(&mut player, 200);
    assert!((23.0..=24.5).contains(&capped), "{capped} ticks");
    let none = rewound_ticks(&mut player, 0);
    assert!(none <= 2.0, "{none} ticks");
}

#[test]
fn quic_packets_are_not_taken_for_other_protocols() {
    // The server must not invite clients to vary the bit that marks QUIC.
    let server = lag_server(PumpOptions {
        require_seat_ticket: false,
        ..sampling()
    });
    let (sent, answered) = quic_exchange(server.udp, 60);
    assert!(answered * 10 >= sent * 9, "{answered} of {sent} answered");
}

#[test]
fn late_replies_raise_the_round_trip_only_when_they_persist() {
    let mut filter = RttFilter::default();
    assert_eq!(filter.rtt_ms(), None);
    for sample in [40.0, 41.0, 39.0] {
        filter.add(sample);
    }
    assert_eq!(filter.rtt_ms(), Some(39.0));
    // A burst of delayed replies, as a lag switch produces, changes nothing.
    for _ in 0..7 {
        filter.add(300.0);
        assert_eq!(filter.rtt_ms(), Some(39.0));
    }
    // A link that stays slow is believed once the fast samples have left.
    filter.add(300.0);
    assert_eq!(filter.rtt_ms(), Some(300.0));
    // An improvement shows at once.
    filter.add(20.0);
    assert_eq!(filter.rtt_ms(), Some(20.0));
}

/// How far the client's idea of the server clock is off, in milliseconds. Both
/// run in this process, so the truth is at hand.
fn clock_error(player: &mut Player) -> f64 {
    let estimate = player.client.server_time_now().expect("a clock");
    let truth = engine_bus::clock::mono_ns() as f64 / 1_000_000.0;
    estimate - truth
}

fn synced(mut player: Player) -> Player {
    player.player_id();
    player.poll_for(Duration::from_millis(1_500));
    player
}

#[test]
fn a_client_finds_the_server_clock_over_udp_and_websockets() {
    let server = lag_server(sampling());
    for mut player in [
        synced(udp_player(&server, server.udp)),
        synced(ws_player(&server)),
    ] {
        let error = clock_error(&mut player);
        assert!(error.abs() < 8.0, "off by {error} ms");
    }
}

#[test]
fn a_slow_but_even_link_does_not_skew_the_server_clock() {
    let server = lag_server(sampling());
    let delay = Duration::from_millis(75);
    let over_udp = slow_udp(server.udp, Arc::new(AtomicU64::new(75)));
    let over_ws = slow_link(server.ws, delay);
    let websocket = player(&server, |client, token| {
        let url = format!("ws://{over_ws}/ws/den?seatToken={token}");
        client.join_ws(&url, policy(), CLIENT_BEAT).unwrap();
    });
    for mut player in [synced(udp_player(&server, over_udp)), synced(websocket)] {
        let error = clock_error(&mut player);
        // Without allowing for the trip it would be 75 ms behind.
        assert!(error.abs() < 20.0, "off by {error} ms");
        let round_trip = player.client.clock_round_trip().unwrap();
        assert!((140.0..230.0).contains(&round_trip), "{round_trip} ms");
    }
}

#[test]
fn synced_state_says_when_it_is_from() {
    let server = Server::start(GameConfig::default(), Some(CONTROL_WAT), sampling());
    let mut player = synced(udp_player(&server, server.udp));
    let (tick, server_ms) = player.client.state_time().expect("stamped state");
    assert!(tick > 0, "tick {tick}");
    // The snapshot was taken when the player joined, a moment ago.
    let age = player.client.server_time_now().unwrap() - server_ms;
    assert!((0.0..2_500.0).contains(&age), "{age} ms old");
}

/// A synced entity 1 whose `x` moves one unit per tick. Any input is answered
/// with where it was for this player: `LAG_WAT`'s reply.
const SHOOT_WAT: &str = r#"
    (module
      (import "env" "host_register_schema" (func $schema (param i32 i32)))
      (import "env" "host_entity_set_f32" (func $set (param i32 i32 i32 f32)))
      (import "env" "host_entity_flush" (func $flush))
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_rewind_record" (func $record (param i32 f32 f32 f32)))
      (import "env" "host_rewind_at_rtt"
        (func $rewound (param i32 i32 f32 i32) (result i32)))
      (memory (export "memory") 2)
      (data (i32.const 128) "0:2:x")
      (global $tick (mut i32) (i32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_create") (call $schema (i32.const 128) (i32.const 5)))
      (func (export "on_tick") (param i32 f32)
        (local $x f32)
        (global.set $tick (local.get 0))
        (local.set $x (f32.convert_i32_s (local.get 0)))
        (call $set (i32.const 1) (i32.const 0) (i32.const 1) (local.get $x))
        (call $flush)
        (call $record (i32.const 1) (local.get $x) (f32.const 0) (f32.const 0)))
      (func (export "on_input") (param i32 i32 i32)
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 114))
        (f32.store (i32.const 4) (f32.convert_i32_s (global.get $tick)))
        (drop (call $rewound (i32.const 1) (local.get 0) (f32.const 60) (i32.const 64)))
        (f32.store (i32.const 8) (f32.load (i32.const 64)))
        (f32.store (i32.const 12) (f32.const 0))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 16)))
    )
"#;

/// Draw the moving entity smoothed, "shoot", and compare what was on screen with
/// where the server says it was. Returns the differences in ticks.
fn shoot(mut player: Player) -> Vec<f32> {
    player.client.interpolate("x", FieldRule::default());
    player.client.set_interpolation(120.0, 100.0);
    player.player_id();
    player.poll_for(Duration::from_millis(2_500));
    (0..5)
        .map(|_| {
            player.poll_for(Duration::from_millis(150));
            let time = player.client.render_time_now().expect("a clock");
            let seen = player.client.sample_f32(1, "x", time).expect("the target");
            let answered = message("r");
            player.events.retain(|event| !answered(event));
            assert!(player.client.send_msg_net("shot", b""));
            player.until("the reply", message("r"));
            let reply = player.events.iter().find_map(|event| match event {
                ClientEvent::Message { kind, payload } if kind == "r" => Some(lag_reply(payload)),
                _ => None,
            });
            reply.unwrap().1 - seen
        })
        .collect()
}

fn shooting_range() -> Server {
    let mut config = GameConfig::default();
    config.features.rewind = true;
    Server::start(config, Some(SHOOT_WAT), sampling())
}

/// The middle difference, which one stalled test run cannot upset.
fn middle(mut differences: Vec<f32>) -> f32 {
    differences.sort_by(f32::total_cmp);
    differences[differences.len() / 2]
}

#[test]
fn what_a_udp_player_sees_is_what_the_server_rewinds_to() {
    let server = shooting_range();
    let link = slow_udp(server.udp, Arc::new(AtomicU64::new(75)));
    let off = shoot(udp_player(&server, link));
    // The view delay alone is 7 ticks and the round trip 9.
    assert!(middle(off.clone()).abs() <= 2.5, "ticks off: {off:?}");
}

#[test]
fn what_a_websocket_player_sees_is_what_the_server_rewinds_to() {
    let server = shooting_range();
    let link = slow_link(server.ws, Duration::from_millis(75));
    let player = player(&server, |client, token| {
        let url = format!("ws://{link}/ws/den?seatToken={token}");
        client.join_ws(&url, policy(), CLIENT_BEAT).unwrap();
    });
    let off = shoot(player);
    assert!(middle(off.clone()).abs() <= 2.5, "ticks off: {off:?}");
}

/// `SHOOT_WAT` with a ball of radius 1.5 on the moving entity. A command holds
/// where the player aimed (`x`, f32); the room fires a ray there from below, as
/// seen by that player and as things are now, and reports both: message `h` =
/// `[hit as seen i32][hit now i32]`.
const HITBOX_WAT: &str = r#"
    (module
      (import "env" "host_register_schema" (func $schema (param i32 i32)))
      (import "env" "host_entity_set_f32" (func $set (param i32 i32 i32 f32)))
      (import "env" "host_entity_flush" (func $flush))
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_rewind_record" (func $record (param i32 f32 f32 f32)))
      (import "env" "host_hitbox_sphere"
        (func $sphere (param i32 i32 f32 f32 f32 f32)))
      (import "env" "host_rewind_raycast"
        (func $ray (param i32 f32 f32 f32 f32 f32 f32 f32 i32 i32) (result i32)))
      (memory (export "memory") 2)
      (data (i32.const 128) "0:2:x")
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_create")
        (call $schema (i32.const 128) (i32.const 5))
        (call $sphere (i32.const 1) (i32.const 7)
          (f32.const 0) (f32.const 0) (f32.const 0) (f32.const 1.5)))
      (func (export "on_tick") (param i32 f32)
        (local $x f32)
        (local.set $x (f32.convert_i32_s (local.get 0)))
        (call $set (i32.const 1) (i32.const 0) (i32.const 1) (local.get $x))
        (call $flush)
        (call $record (i32.const 1) (local.get $x) (f32.const 0) (f32.const 0)))
      (func $fire (param $shooter i32) (param $aim f32) (result i32)
        (call $ray (local.get $shooter)
          (local.get $aim) (f32.const -10) (f32.const 0)
          (f32.const 0) (f32.const 1) (f32.const 0)
          (f32.const 100) (i32.const -1) (i32.const 64)))
      (func (export "on_command") (param $pid i32) (param i32) (param $ptr i32) (param i32)
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 104))
        (i32.store (i32.const 4)
          (call $fire (local.get $pid) (f32.load (local.get $ptr))))
        (i32.store (i32.const 8)
          (call $fire (i32.const 0) (f32.load (local.get $ptr))))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 12)))
    )
"#;

/// Shoot ten times at where the moving target is drawn. Returns the shots that
/// hit with lag compensation, and without it.
fn fire_at_what_is_seen(mut player: Player) -> (usize, usize) {
    player.client.interpolate("x", FieldRule::default());
    player.client.set_interpolation(120.0, 100.0);
    player.player_id();
    player.poll_for(Duration::from_millis(2_500));
    let (mut as_seen, mut as_now) = (0, 0);
    for _ in 0..10 {
        player.poll_for(Duration::from_millis(100));
        let time = player.client.render_time_now().expect("a clock");
        let aim = player.client.sample_f32(1, "x", time).expect("the target");
        let answered = message("h");
        player.events.retain(|event| !answered(event));
        assert!(player.client.send_command_net(&aim.to_le_bytes()).is_some());
        player.until("the verdict", message("h"));
        for event in &player.events {
            if let ClientEvent::Message { kind, payload } = event
                && kind == "h"
            {
                as_seen += usize::from(payload[0] != 0);
                as_now += usize::from(payload[4] != 0);
                break;
            }
        }
    }
    (as_seen, as_now)
}

#[test]
fn shots_at_what_a_player_sees_hit() {
    let mut config = GameConfig::default();
    config.features.rewind = true;
    let server = Server::start(config, Some(HITBOX_WAT), sampling());
    let link = slow_udp(server.udp, Arc::new(AtomicU64::new(75)));
    let (as_seen, as_now) = fire_at_what_is_seen(udp_player(&server, link));
    assert!(as_seen >= 9, "only {as_seen} of 10 hit");
    assert_eq!(as_now, 0, "the target has long moved on");
}
