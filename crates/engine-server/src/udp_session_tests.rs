//! The native client's UDP session against the real network pump and simulation.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use cyg_client::session::{Heartbeat, ReconnectPolicy};
use cyg_client::{ClientEvent, ClientState};
use engine_config::GameConfig;
use engine_webrtc_protocol::secure::{SECURE_DATA, SECURE_HELLO, SECURE_WELCOME, UdpSecret};
use engine_webrtc_protocol::{FrameFlags, Opcode, decode_frame, encode_close, encode_frame};

use crate::net::PumpOptions;
use crate::review_tests::{ECHO_WAT, Server, wait_until};

/// Holds the seat of every dropped player, echoes inputs, and removes a player
/// whose input starts with `k`.
pub(crate) const HOLD_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_allow_reconnection" (func $hold (param i32 i32)))
      (import "env" "host_kick_player" (func $kick (param i32)))
      (memory (export "memory") 2)
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_drop") (param i32) (call $hold (local.get 0) (i32.const 60)))
      (func (export "on_input") (param i32 i32 i32)
        (if (i32.eq (i32.load8_u (i32.add (local.get 1) (i32.const 3))) (i32.const 107))
          (then (call $kick (local.get 0)))
          (else (call $bcast (i32.const 1) (local.get 1) (local.get 2)))))
    )
"#;

pub(crate) const REFUSE_WAT: &str = r#"
    (module
      (memory (export "memory") 1)
      (func (export "on_auth") (param i32) (result i32) (i32.const 0)))
"#;

pub(crate) const CLIENT_BEAT: Heartbeat = Heartbeat {
    interval_ms: 50,
    timeout_ms: 400,
};

pub(crate) fn options() -> PumpOptions {
    PumpOptions {
        require_seat_ticket: true,
        heartbeat_idle_ms: 600,
        ..PumpOptions::default()
    }
}

pub(crate) fn policy() -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: true,
        max_retries: 20,
        min_delay_ms: 50,
        max_delay_ms: 200,
    }
}

pub(crate) struct Player {
    pub(crate) client: ClientState,
    /// Everything the client has reported so far.
    pub(crate) events: Vec<ClientEvent>,
}

impl Player {
    fn join(server: &Server, addr: SocketAddr, policy: ReconnectPolicy) -> Self {
        let token = server.ticket("den");
        let mut client = ClientState::new();
        client
            .join_udp(&addr.to_string(), &token, policy, CLIENT_BEAT)
            .unwrap();
        Self {
            client,
            events: Vec::new(),
        }
    }

    pub(crate) fn poll(&mut self) {
        self.client.poll_net();
        while let Some(event) = self.client.pop_event() {
            self.events.push(event);
        }
    }

    pub(crate) fn until(&mut self, what: &str, done: impl Fn(&ClientEvent) -> bool) {
        wait_until(what, || {
            self.poll();
            self.events.iter().any(&done)
        });
    }

    pub(crate) fn poll_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn player_id(&mut self) -> i32 {
        self.until("the seat", |e| matches!(e, ClientEvent::Joined { .. }));
        let ids = self.events.iter().filter_map(|e| match e {
            ClientEvent::Joined { player_id } => Some(*player_id),
            _ => None,
        });
        let mut ids = ids;
        ids.next_back().unwrap()
    }

    pub(crate) fn count(&self, wanted: impl Fn(&ClientEvent) -> bool) -> usize {
        self.events.iter().filter(|e| wanted(e)).count()
    }
}

pub(crate) fn message(kind: &str) -> impl Fn(&ClientEvent) -> bool {
    move |event| matches!(event, ClientEvent::Message { kind: k, .. } if k == kind)
}

/// Datagrams a relay saw, each marked `true` if it went to the server.
type Seen = Arc<Mutex<Vec<(bool, Vec<u8>)>>>;

/// A UDP relay that can cut the network. Every client address gets its own
/// upstream socket, so the server sees a reconnecting client as a new peer.
struct Relay {
    addr: SocketAddr,
    cut: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Every datagram seen, and whether it went to the server.
    seen: Seen,
    /// Datagrams to slip in, as if from the other end.
    forge: mpsc::Sender<(bool, Vec<u8>)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    fn start(server: SocketAddr) -> Self {
        let front = UdpSocket::bind("127.0.0.1:0").unwrap();
        front.set_nonblocking(true).unwrap();
        let addr = front.local_addr().unwrap();
        let cut = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (cut_flag, stop_flag) = (cut.clone(), stop.clone());
        let seen = Seen::default();
        let record = seen.clone();
        let (forge, forged) = mpsc::channel::<(bool, Vec<u8>)>();
        let thread = std::thread::spawn(move || {
            let mut routes: Vec<(SocketAddr, UdpSocket)> = Vec::new();
            let mut buf = [0u8; 2048];
            while !stop_flag.load(Ordering::Relaxed) {
                let cut = cut_flag.load(Ordering::Relaxed);
                while let Ok((n, from)) = front.recv_from(&mut buf) {
                    let at = routes.iter().position(|(a, _)| *a == from);
                    let at = at.unwrap_or_else(|| {
                        let up = UdpSocket::bind("127.0.0.1:0").unwrap();
                        up.set_nonblocking(true).unwrap();
                        up.connect(server).unwrap();
                        routes.push((from, up));
                        routes.len() - 1
                    });
                    record.lock().unwrap().push((true, buf[..n].to_vec()));
                    if !cut {
                        let _ = routes[at].1.send(&buf[..n]);
                    }
                }
                for (client, up) in &routes {
                    while let Ok(n) = up.recv(&mut buf) {
                        record.lock().unwrap().push((false, buf[..n].to_vec()));
                        if !cut {
                            let _ = front.send_to(&buf[..n], client);
                        }
                    }
                }
                // Into the newest connection.
                while let Ok((to_server, packet)) = forged.try_recv() {
                    if let Some((client, up)) = routes.last() {
                        let _ = if to_server {
                            up.send(&packet)
                        } else {
                            front.send_to(&packet, client)
                        };
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        Self {
            addr,
            cut,
            stop,
            seen,
            forge,
            thread: Some(thread),
        }
    }

    fn set_cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::Relaxed);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[test]
fn a_quiet_session_stays_seated_and_leaving_frees_the_seat() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let mut player = Player::join(&server, server.udp, policy());
    player.player_id();

    // Longer than both sides' silence limits, with nothing but heartbeats.
    player.poll_for(Duration::from_millis(1_500));
    assert_eq!(server.connected("den"), 1);
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::Dropped { .. } | ClientEvent::Pong { .. })),
        0,
        "{:?}",
        player.events
    );

    assert!(player.client.leave_net());
    player.until("left", |e| *e == ClientEvent::Left { code: 4000 });
    // The room holds dropped seats; a leave must not be treated as a drop.
    wait_until("the seat", || server.connected("den") == 0);
    player.poll_for(Duration::from_millis(600));
    assert_eq!(player.count(|e| matches!(e, ClientEvent::Left { .. })), 1);
    assert!(!player.client.send_input_net(true, 1, b"gone"));
}

#[test]
fn a_cut_connection_is_resumed_with_the_same_seat() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let relay = Relay::start(server.udp);
    let mut player = Player::join(&server, relay.addr, policy());
    let id = player.player_id();
    // Use up some sequence numbers on the first connection.
    for _ in 0..5 {
        assert!(player.client.send_msg_net("before", b"1"));
    }
    wait_until("echoes", || {
        player.poll();
        player.count(message("before")) == 5
    });

    relay.set_cut(true);
    player.until("the loss", |e| *e == ClientEvent::Dropped { code: 1006 });
    assert!(player.client.send_msg_net("held", b"2"), "kept for later");
    assert!(!player.client.send_input_net(false, 1, b"stale"));
    player.poll_for(Duration::from_millis(300));
    relay.set_cut(false);

    // The server notices the silence from the heartbeats, long before its
    // general idle limit or an undeliverable reliable packet would.
    let restored = Instant::now();
    player.until("the resume", |e| *e == ClientEvent::Reconnected);
    assert!(restored.elapsed() < Duration::from_secs(3));
    assert_eq!(player.player_id(), id, "same seat");
    player.until("the held message", message("held"));
    assert_eq!(player.count(message("held")), 1);
    // The new connection carries traffic both ways.
    for _ in 0..40 {
        assert!(player.client.send_msg_net("after", b"3"));
        player.poll();
    }
    wait_until("echoes", || {
        player.poll();
        player.count(message("after")) == 40
    });
    player.poll_for(Duration::from_millis(700));
    assert_eq!(server.connected("den"), 1);
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::Dropped { .. })),
        1
    );
}

#[test]
fn a_cut_connection_is_resumed_without_required_tickets() {
    // The default setting: a join the server cannot honour yet is still
    // acknowledged, so the client has to ask again.
    let lenient = PumpOptions {
        require_seat_ticket: false,
        ..options()
    };
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), lenient);
    let relay = Relay::start(server.udp);
    let mut player = Player::join(&server, relay.addr, policy());
    let id = player.player_id();
    // Long enough for heartbeats to reach the server.
    player.poll_for(Duration::from_millis(200));

    relay.set_cut(true);
    player.until("the loss", |e| *e == ClientEvent::Dropped { code: 1006 });
    // Restored at once, while the server still counts the old connection.
    relay.set_cut(false);
    let restored = Instant::now();
    player.until("the resume", |e| *e == ClientEvent::Reconnected);
    assert!(restored.elapsed() < Duration::from_secs(3));
    assert_eq!(player.player_id(), id, "same seat");
    player.poll_for(Duration::from_millis(700));
    assert_eq!(server.connected("den"), 1);
    assert_eq!(server.connected("lobby_room"), 0, "no stray player");
}

#[test]
fn reconnection_gives_up_when_the_server_stays_unreachable() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let relay = Relay::start(server.udp);
    let mut player = Player::join(
        &server,
        relay.addr,
        ReconnectPolicy {
            max_retries: 1,
            ..policy()
        },
    );
    player.player_id();
    relay.set_cut(true);
    // One attempt fails once its join cannot be delivered, after some seconds.
    let end = Instant::now() + Duration::from_secs(15);
    while !player.events.contains(&ClientEvent::Left { code: 4003 }) {
        assert!(Instant::now() < end, "{:?}", player.events);
        player.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::AttemptFailed { .. })),
        1
    );
}

#[test]
fn a_kicked_player_is_told_and_does_not_come_back() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let mut player = Player::join(&server, server.udp, policy());
    player.player_id();
    player.client.send_input_net(true, 1, b"\0\0\0k");
    player.until("the notice", |e| *e == ClientEvent::Left { code: 4001 });
    player.poll_for(Duration::from_millis(700));
    assert_eq!(server.connected("den"), 0);
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::Dropped { .. })),
        0
    );
}

#[test]
fn a_refused_join_fails_without_waiting_for_the_timeout() {
    let server = Server::start(GameConfig::default(), Some(REFUSE_WAT), options());
    let started = Instant::now();
    let mut player = Player::join(&server, server.udp, policy());
    player.until("the refusal", |e| {
        *e == ClientEvent::AttemptFailed { code: 1008 }
    });
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(player.count(|e| matches!(e, ClientEvent::Joined { .. })), 0);
}

#[test]
fn a_server_shutting_down_tells_its_players() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), options());
    let mut player = Player::join(&server, server.udp, policy());
    player.player_id();
    let patient = Instant::now();
    server.host.shutdown();
    player.until("the notice", |e| *e == ClientEvent::Dropped { code: 1001 });
    assert!(patient.elapsed() < Duration::from_secs(2));
}

#[test]
fn leftover_packets_do_not_seat_anyone() {
    // Without required tickets, any datagram may create a player.
    let server = Server::start(
        GameConfig::default(),
        Some(ECHO_WAT),
        PumpOptions::default(),
    );
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(400)))
        .unwrap();
    let mut scratch = BytesMut::new();
    for opcode in [Opcode::Ping, Opcode::Ack, Opcode::Leave] {
        let frame = encode_frame(opcode, 0, 1, 0, &[0; 6], &mut scratch);
        socket.send_to(&frame, server.udp).unwrap();
    }
    let mut buf = [0u8; 64];
    assert!(socket.recv(&mut buf).is_err(), "no reply");
    assert_eq!(server.connected("lobby_room"), 0);
}

#[test]
fn a_single_ping_does_not_shorten_the_idle_limit() {
    let options = PumpOptions {
        require_seat_ticket: false,
        ..options()
    };
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), options);
    let mut client = ClientState::new();
    client.connect_udp(&server.udp.to_string()).unwrap();
    client.send_input_net(true, 1, b"hi");
    wait_until("the seat", || {
        client.poll_net();
        server.connected("lobby_room") == 1
    });
    // Measuring latency once is not a promise to keep pinging.
    let ping = client.encode_ping(5);
    client.send_packet_net(&ping);
    let end = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < end {
        client.poll_net();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(server.connected("lobby_room"), 1);
}

fn encrypting(secret: UdpSecret, required: bool) -> PumpOptions {
    PumpOptions {
        udp_secret: Some(secret),
        require_udp_encryption: required,
        ..options()
    }
}

/// A player joining over encrypted UDP, and the seat token behind it.
fn join_secure(server: &Server, addr: SocketAddr, secret: UdpSecret) -> (Player, String) {
    let token = server.ticket("den");
    let credential = secret.issue(&token).unwrap();
    let mut client = ClientState::new();
    client
        .join_udp_secure(&addr.to_string(), &credential, policy(), CLIENT_BEAT)
        .unwrap();
    let player = Player {
        client,
        events: Vec::new(),
    };
    (player, token)
}

fn holds(packet: &[u8], secret: &[u8]) -> bool {
    packet.windows(secret.len()).any(|w| w == secret)
}

#[test]
fn an_encrypted_session_plays_resumes_and_leaves() {
    let secret = UdpSecret::random().unwrap();
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), encrypting(secret, true));
    let relay = Relay::start(server.udp);
    let (mut player, token) = join_secure(&server, relay.addr, secret);
    // Sent before the handshake is answered: kept until it is.
    assert!(player.client.send_msg_net("early", b"1"));
    let id = player.player_id();
    player.until("the early message", message("early"));

    // Large enough to be fragmented.
    let words = b"attack at dawn ".repeat(400);
    for _ in 0..10 {
        assert!(player.client.send_msg_net("orders", &words));
    }
    wait_until("echoes", || {
        player.poll();
        player.count(message("orders")) == 10
    });
    assert!(player.events.iter().all(|e| match e {
        ClientEvent::Message { kind, payload } if kind == "orders" => *payload == words,
        _ => true,
    }));

    relay.set_cut(true);
    player.until("the loss", |e| *e == ClientEvent::Dropped { code: 1006 });
    assert!(player.client.send_msg_net("held", b"2"));
    player.poll_for(Duration::from_millis(300));
    relay.set_cut(false);
    player.until("the resume", |e| *e == ClientEvent::Reconnected);
    assert_eq!(player.player_id(), id, "same seat");
    player.until("the held message", message("held"));

    assert!(player.client.leave_net());
    player.until("left", |e| *e == ClientEvent::Left { code: 4000 });
    wait_until("the seat", || server.connected("den") == 0);

    let seen = relay.seen.lock().unwrap();
    assert!(seen.len() > 40);
    for (_, packet) in seen.iter() {
        assert!(
            [SECURE_HELLO, SECURE_WELCOME, SECURE_DATA].contains(&packet[0]),
            "a plain packet: {packet:?}"
        );
        assert!(!holds(packet, token.as_bytes()), "the seat token showed");
        assert!(!holds(packet, b"attack at dawn"), "a message showed");
    }
}

#[test]
fn forged_and_repeated_packets_do_nothing_to_an_encrypted_session() {
    // Plain UDP is allowed here, but not on an encrypted connection.
    let secret = UdpSecret::random().unwrap();
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), encrypting(secret, false));
    let relay = Relay::start(server.udp);
    let (mut player, _) = join_secure(&server, relay.addr, secret);
    player.player_id();
    assert!(player.client.send_msg_net("once", b"1"));
    player.until("the echo", message("once"));

    let recorded: Vec<Vec<u8>> = relay
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(to_server, _)| *to_server)
        .map(|(_, packet)| packet.clone())
        .collect();
    let mut scratch = BytesMut::new();
    let leave = encode_frame(Opcode::Leave, 0, 900, 0, &[], &mut scratch);
    let close = encode_close(4001, &mut scratch);
    let mut forged = encode_frame(Opcode::Input, 0, 901, 0, b"\0\0\0kick", &mut scratch).to_vec();
    for packet in recorded.iter().cloned().chain([leave.to_vec(), forged.clone()]) {
        relay.forge.send((true, packet)).unwrap();
    }
    forged[0] = SECURE_DATA;
    relay.forge.send((true, forged.clone())).unwrap();
    relay.forge.send((false, close.to_vec())).unwrap();
    relay.forge.send((false, forged)).unwrap();

    // A recorded hello from elsewhere is not answered: the seat is taken.
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    stranger
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let hello = recorded.iter().find(|p| p[0] == SECURE_HELLO).unwrap();
    stranger.send_to(hello, server.udp).unwrap();
    assert!(stranger.recv(&mut [0u8; 256]).is_err(), "answered a replay");

    player.poll_for(Duration::from_millis(700));
    assert_eq!(player.count(message("once")), 1);
    assert_eq!(server.connected("den"), 1);
    assert_eq!(
        player.count(|e| matches!(
            e,
            ClientEvent::Dropped { .. } | ClientEvent::Left { .. }
        )),
        0,
        "{:?}",
        player.events
    );
}

#[test]
fn plain_udp_is_ignored_when_encryption_is_required() {
    let secret = UdpSecret::random().unwrap();
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), encrypting(secret, true));
    let token = server.ticket("den");
    let mut client = ClientState::new();
    client
        .join_udp(&server.udp.to_string(), &token, policy(), CLIENT_BEAT)
        .unwrap();
    let end = Instant::now() + Duration::from_millis(500);
    while Instant::now() < end {
        client.poll_net();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(server.connected("den"), 0);
    // The ticket was not even looked at.
    let now = engine_bus::clock::mono_ns() / 1_000_000;
    assert!(server.host.rooms.seat_room(&token, now).is_some());

    // A credential from another server is no use either.
    let (mut stranger, _) = join_secure(&server, server.udp, UdpSecret::random().unwrap());
    stranger.poll_for(Duration::from_millis(500));
    assert_eq!(server.connected("den"), 0);
}

#[test]
fn an_encrypted_player_is_told_when_removed() {
    let secret = UdpSecret::random().unwrap();
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), encrypting(secret, true));
    let (mut player, _) = join_secure(&server, server.udp, secret);
    player.player_id();
    player.client.send_input_net(true, 1, b"\0\0\0k");
    player.until("the notice", |e| *e == ClientEvent::Left { code: 4001 });
    assert_eq!(server.connected("den"), 0);
}

#[test]
fn reliable_inputs_run_in_the_order_they_were_sent() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), PumpOptions::default());
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let mut scratch = BytesMut::new();
    let mut send = |seq: u16| {
        let body = [b'#', seq as u8];
        let flags = FrameFlags::RELIABLE.bits();
        let frame = encode_frame(Opcode::Input, flags, seq, 0, &body, &mut scratch);
        socket.send_to(&frame, server.udp).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    };
    // As if some were lost and sent again.
    for seq in [1, 3, 5, 4, 2, 6] {
        send(seq);
    }
    let mut echoed = Vec::new();
    let mut buf = [0u8; 256];
    while echoed.len() < 6 {
        let n = socket.recv(&mut buf).expect("an echo");
        if let Ok((hdr, [b'#', number])) = decode_frame(&buf[..n])
            && hdr.opcode == Opcode::Delta as u8
            && !echoed.contains(number)
        {
            echoed.push(*number);
        }
    }
    assert_eq!(echoed, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn a_lost_last_command_still_arrives() {
    let options = PumpOptions {
        tick_rate: 60,
        ..options()
    };
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options);
    let relay = Relay::start(server.udp);
    let mut player = Player::join(&server, relay.addr, policy());
    player.player_id();
    assert_eq!(player.client.tick_rate(), Some(60));

    // The only frame carrying it is lost, and no later command follows.
    relay.set_cut(true);
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(player.client.send_command_net(b"jump"), Some(1));
    std::thread::sleep(Duration::from_millis(20));
    relay.set_cut(false);
    player.until("the acknowledgement", |e| {
        matches!(e, ClientEvent::CommandAck { number: 1, .. })
    });
}
