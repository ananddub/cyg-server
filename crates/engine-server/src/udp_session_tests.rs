//! The native client's UDP session against the real network pump and simulation.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use cyg_client::session::{Heartbeat, ReconnectPolicy};
use cyg_client::{ClientEvent, ClientState};
use engine_config::GameConfig;
use engine_webrtc_protocol::{Opcode, encode_frame};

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

/// A UDP relay that can cut the network. Every client address gets its own
/// upstream socket, so the server sees a reconnecting client as a new peer.
struct Relay {
    addr: SocketAddr,
    cut: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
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
                    if !cut {
                        let _ = routes[at].1.send(&buf[..n]);
                    }
                }
                for (client, up) in &routes {
                    while let Ok(n) = up.recv(&mut buf) {
                        if !cut {
                            let _ = front.send_to(&buf[..n], client);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        Self {
            addr,
            cut,
            stop,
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
