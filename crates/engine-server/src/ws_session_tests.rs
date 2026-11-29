//! The native client's WebSocket session against the real network pump and
//! simulation, and the server's idle rules for WebSocket peers.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cyg_client::session::ReconnectPolicy;
use cyg_client::{ClientEvent, ClientState};
use engine_config::GameConfig;
use tungstenite::{Message, WebSocket};

use crate::net::PumpOptions;
use crate::review_tests::{ECHO_WAT, Server, wait_until};
use crate::udp_session_tests::{
    CLIENT_BEAT, HOLD_WAT, Player, REFUSE_WAT, message, options, policy,
};

fn url(address: SocketAddr, token: &str) -> String {
    format!("ws://{address}/ws/den?seatToken={token}")
}

fn join(server: &Server, address: SocketAddr, policy: ReconnectPolicy) -> Player {
    let token = server.ticket("den");
    let mut client = ClientState::new();
    client
        .join_ws(&url(address, &token), policy, CLIENT_BEAT)
        .unwrap();
    Player {
        client,
        events: Vec::new(),
    }
}

/// A TCP relay that can lose the network. `cut` silences every connection made so
/// far, for good, without closing it; `refuse` closes new connections.
struct Relay {
    addr: SocketAddr,
    generation: Arc<AtomicUsize>,
    refuse: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Relay {
    fn start(server: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let generation = Arc::new(AtomicUsize::new(0));
        let refuse = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (current, refusing, stopping) = (generation.clone(), refuse.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let Ok((client, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                };
                if refusing.load(Ordering::Relaxed) {
                    continue;
                }
                client.set_nonblocking(false).unwrap();
                let upstream = TcpStream::connect(server).unwrap();
                let born = current.load(Ordering::Relaxed);
                for (from, to) in [(&client, &upstream), (&upstream, &client)] {
                    let from = from.try_clone().unwrap();
                    let to = to.try_clone().unwrap();
                    pipe(from, to, born, current.clone(), stopping.clone());
                }
            }
        });
        Self {
            addr,
            generation,
            refuse,
            stop,
        }
    }

    fn cut(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Copy one direction while the connection is of the current generation.
fn pipe(
    mut from: TcpStream,
    mut to: TcpStream,
    born: usize,
    current: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
) {
    from.set_read_timeout(Some(Duration::from_millis(10)))
        .unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while !stop.load(Ordering::Relaxed) {
            let dead = current.load(Ordering::Relaxed) != born;
            match from.read(&mut buf) {
                // A dead connection swallows everything, closes included.
                Ok(0) if !dead => break,
                Ok(n) if !dead => {
                    if to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                Ok(0) => std::thread::sleep(Duration::from_millis(10)),
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        if current.load(Ordering::Relaxed) == born {
            let _ = to.shutdown(Shutdown::Both);
        }
    });
}

#[test]
fn a_quiet_websocket_session_stays_seated_and_leaving_frees_the_seat() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let mut player = join(&server, server.ws, policy());
    player.player_id();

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
    player.poll_for(Duration::from_millis(500));
    assert_eq!(player.count(|e| matches!(e, ClientEvent::Left { .. })), 1);
    assert!(!player.client.send_input_net(true, 1, b"gone"));
}

#[test]
fn a_cut_websocket_is_resumed_with_the_same_seat() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let relay = Relay::start(server.ws);
    let mut player = join(&server, relay.addr, policy());
    let id = player.player_id();
    assert!(player.client.send_msg_net("before", b"1"));
    player.until("the echo", message("before"));
    player.poll_for(Duration::from_millis(200));

    relay.cut();
    player.until("the loss", |e| *e == ClientEvent::Dropped { code: 1006 });
    assert!(player.client.send_msg_net("held", b"2"), "kept for later");
    assert!(!player.client.send_input_net(false, 1, b"stale"));

    let lost = Instant::now();
    player.until("the resume", |e| *e == ClientEvent::Reconnected);
    assert!(lost.elapsed() < Duration::from_secs(3));
    assert_eq!(player.player_id(), id, "same seat");
    player.until("the held message", message("held"));
    assert!(player.client.send_msg_net("after", b"3"));
    player.until("the echo", message("after"));
    player.poll_for(Duration::from_millis(700));
    assert_eq!(player.count(message("held")), 1);
    assert_eq!(server.connected("den"), 1);
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::Dropped { .. })),
        1
    );
}

#[test]
fn websocket_reconnection_gives_up_when_connections_keep_failing() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let relay = Relay::start(server.ws);
    let mut player = join(
        &server,
        relay.addr,
        ReconnectPolicy {
            max_retries: 2,
            ..policy()
        },
    );
    player.player_id();
    relay.refuse.store(true, Ordering::Relaxed);
    relay.cut();
    player.until("giving up", |e| *e == ClientEvent::Left { code: 4003 });
    assert_eq!(
        player.count(|e| matches!(e, ClientEvent::AttemptFailed { .. })),
        2
    );
}

#[test]
fn a_kicked_websocket_player_is_told_and_does_not_come_back() {
    let server = Server::start(GameConfig::default(), Some(HOLD_WAT), options());
    let mut player = join(&server, server.ws, policy());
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
fn a_refused_websocket_join_fails_without_waiting_for_the_timeout() {
    let server = Server::start(GameConfig::default(), Some(REFUSE_WAT), options());
    let started = Instant::now();
    let mut player = join(&server, server.ws, policy());
    player.until("the refusal", |e| {
        *e == ClientEvent::AttemptFailed { code: 1008 }
    });
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(player.count(|e| matches!(e, ClientEvent::Joined { .. })), 0);
}

#[test]
fn a_refused_websocket_join_propagates_auth_error_code_and_message() {
    let wat = r#"
        (module
          (import "env" "host_auth_error" (func $auth_err (param i32 i32 i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 0) "level too low")
          (func (export "on_auth") (param i32) (result i32)
            (call $auth_err (local.get 0) (i32.const 4003) (i32.const 0) (i32.const 13))
            (i32.const 0)))
    "#;
    let server = Server::start(GameConfig::default(), Some(wat), options());
    let mut player = join(&server, server.ws, policy());
    player.until("structured auth error", |e| {
        *e == ClientEvent::AuthError {
            code: 4003,
            message: "level too low".into(),
        }
    });
    player.until("attempt failed", |e| {
        *e == ClientEvent::AttemptFailed { code: 1008 }
    });
    assert_eq!(player.count(|e| matches!(e, ClientEvent::Joined { .. })), 0);
}

#[test]
fn a_server_shutting_down_closes_websockets_with_a_reason() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), options());
    let mut player = join(&server, server.ws, policy());
    player.player_id();
    server.host.shutdown();
    player.until("the notice", |e| *e == ClientEvent::Dropped { code: 1001 });
}

#[test]
fn connecting_never_blocks_the_caller() {
    // Accepts the TCP connection and never answers the handshake.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = silent.local_addr().unwrap();
    let mut client = ClientState::new();
    for bad in ["https://127.0.0.1/ws/den", "not a url"] {
        assert!(client.join_ws(bad, policy(), CLIENT_BEAT).is_err(), "{bad}");
    }

    let slowest = |client: &mut ClientState, call: &mut dyn FnMut(&mut ClientState)| {
        let started = Instant::now();
        call(client);
        assert!(started.elapsed() < Duration::from_millis(100));
    };
    slowest(&mut client, &mut |c| {
        c.join_ws(&url(address, "t"), policy(), CLIENT_BEAT)
            .unwrap();
    });
    for _ in 0..100 {
        slowest(&mut client, &mut |c| {
            c.send_msg_net("early", b"1");
            c.poll_net();
        });
        std::thread::sleep(Duration::from_millis(2));
    }
    slowest(&mut client, &mut |c| {
        assert!(c.leave_net());
    });
    assert_eq!(client.pop_event(), Some(ClientEvent::Left { code: 4000 }));
}

/// A client that never sends anything of its own, as an idle browser tab does.
fn silent_client(server: &Server) -> WebSocket<TcpStream> {
    let token = server.ticket("den");
    let stream = TcpStream::connect(server.ws).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let (socket, _) = tungstenite::client(url(server.ws, &token), stream).unwrap();
    wait_until("the seat", || server.connected("den") == 1);
    socket
}

fn short_idle() -> PumpOptions {
    PumpOptions {
        idle_timeout_ms: 900,
        ..options()
    }
}

#[test]
fn a_quiet_websocket_client_that_answers_pings_stays_connected() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), short_idle());
    let mut socket = silent_client(&server);
    let end = Instant::now() + Duration::from_millis(3_000);
    while Instant::now() < end {
        // Reading is all it takes to answer a ping.
        if let Ok(Message::Close(_)) = socket.read() {
            break;
        }
    }
    assert_eq!(server.connected("den"), 1);
}

#[test]
fn a_websocket_client_that_stopped_responding_is_dropped() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), short_idle());
    let _socket = silent_client(&server);
    let started = Instant::now();
    wait_until("the eviction", || server.connected("den") == 0);
    assert!(started.elapsed() >= Duration::from_millis(600));
}

/// A target that moves one unit per tick. Any input is answered with where the
/// target is, where it was a round trip ago for this player, and that round trip.
pub(crate) const LAG_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_client_rtt" (func $rtt (param i32) (result f32)))
      (import "env" "host_rewind_record" (func $record (param i32 f32 f32 f32)))
      (import "env" "host_rewind_at_rtt"
        (func $rewound (param i32 i32 f32 i32) (result i32)))
      (memory (export "memory") 2)
      (global $tick (mut i32) (i32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_tick") (param i32 f32)
        (global.set $tick (local.get 0))
        (call $record (i32.const 1) (f32.convert_i32_s (local.get 0))
          (f32.const 0) (f32.const 0)))
      (func (export "on_input") (param i32 i32 i32)
        ;; [message tag][name length u16]["r"][now f32][then f32][rtt f32]
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 114))
        (f32.store (i32.const 4) (f32.convert_i32_s (global.get $tick)))
        (drop (call $rewound (i32.const 1) (local.get 0) (f32.const 60) (i32.const 64)))
        (f32.store (i32.const 8) (f32.load (i32.const 64)))
        (f32.store (i32.const 12) (call $rtt (local.get 0)))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 16)))
    )
"#;

/// `(target now, target rewound, round trip in ms)` from a `LAG_WAT` reply.
pub(crate) fn lag_reply(payload: &[u8]) -> (f32, f32, f32) {
    let at = |i: usize| f32::from_le_bytes(payload[i * 4..i * 4 + 4].try_into().unwrap());
    (at(0), at(1), at(2))
}

pub(crate) fn ask_lag(player: &mut Player) -> (f32, f32, f32) {
    // Only the reply to this question counts.
    let answered = message("r");
    player.events.retain(|event| !answered(event));
    assert!(player.client.send_msg_net("shot", b""));
    player.until("the reply", message("r"));
    let reply = player.events.iter().find_map(|event| match event {
        ClientEvent::Message { kind, payload } if kind == "r" => Some(lag_reply(payload)),
        _ => None,
    });
    reply.unwrap()
}

/// Forwards to `server`, delivering everything `delay` late in each direction.
pub(crate) fn slow_link(server: SocketAddr, delay: Duration) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let Ok((client, _)) = listener.accept() else {
            return;
        };
        let upstream = TcpStream::connect(server).unwrap();
        for (from, to) in [(&client, &upstream), (&upstream, &client)] {
            let (mut from, mut to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
            let (queue, due) = std::sync::mpsc::channel::<(Instant, Vec<u8>)>();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    if queue
                        .send((Instant::now() + delay, buf[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            std::thread::spawn(move || {
                for (at, bytes) in due {
                    std::thread::sleep(at.saturating_duration_since(Instant::now()));
                    if to.write_all(&bytes).is_err() {
                        break;
                    }
                }
                let _ = to.shutdown(Shutdown::Both);
            });
        }
    });
    address
}

#[test]
fn a_websocket_players_view_is_rewound_by_their_round_trip() {
    let mut config = GameConfig::default();
    // Position history is off unless asked for.
    config.features.rewind = true;
    let server = Server::start(config, Some(LAG_WAT), options());
    let link = slow_link(server.ws, Duration::from_millis(75));
    let mut player = join(&server, link, policy());
    player.player_id();
    player.poll_for(Duration::from_millis(2_500));

    let (now, then, rtt) = ask_lag(&mut player);
    assert!((140.0..300.0).contains(&rtt), "round trip {rtt} ms");
    // 60 ticks a second, one unit a tick.
    let expected = rtt * 0.06;
    assert!(
        (now - then - expected).abs() <= 2.0,
        "now {now}, rewound {then}, round trip {rtt} ms"
    );
}

#[test]
fn unrequested_pongs_measure_nothing() {
    let server = Server::start(GameConfig::default(), Some(LAG_WAT), options());
    let mut socket = silent_client(&server);
    // Never reading, so no ping is answered; pongs are only made up.
    let end = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < end {
        socket.send(Message::Pong(vec![0; 8].into())).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
    // An input frame: header of an unreliable input, then a byte.
    socket
        .send(Message::binary(vec![1, 0, 1, 0, 0, 0, 0, 0, 1]))
        .unwrap();
    // Reading answers the real pings, so the input must be handled first.
    std::thread::sleep(Duration::from_millis(300));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(Instant::now() < deadline, "no reply");
        if let Ok(Message::Binary(bytes)) = socket.read()
            && bytes.starts_with(&[2, 1, 0, b'r'])
        {
            let (_, _, rtt) = lag_reply(&bytes[4..]);
            assert_eq!(rtt, 0.0, "a made-up pong was believed: {rtt} ms");
            break;
        }
    }
}
