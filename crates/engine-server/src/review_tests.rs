//! End-to-end regression tests for review findings: a real `cyg-client`, the real
//! network pump and the real simulation loop.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::BytesMut;
use cyg_client::{ClientEvent, ClientState};
use engine_bus::{FrameKind, InputMsg, OutFrame, SeatClaim, SimCommand, Via};
use engine_config::GameConfig;
use engine_net::{MioUdpTransport, MioWsListener};
use engine_webrtc_protocol::{FrameFlags, Opcode, decode_frame, encode_frame};
use tungstenite::Message;

use crate::GameHost;
use crate::net::{PumpOptions, WebRtcControl, run_mio_udp_pump_with_options};

/// Broadcasts every input back to the room, reliably.
pub(crate) const ECHO_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (memory (export "memory") 2)
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_input") (param i32 i32 i32)
        (call $bcast (i32.const 1) (local.get 1) (local.get 2)))
    )
"#;

pub(crate) struct Server {
    pub(crate) host: GameHost,
    pub(crate) udp: SocketAddr,
    pub(crate) ws: SocketAddr,
    pub(crate) webrtc: std::sync::mpsc::Sender<WebRtcControl>,
}

impl Server {
    pub(crate) fn start(cfg: GameConfig, wat: Option<&str>, options: PumpOptions) -> Self {
        let server = Self::start_network(cfg, options);
        let key = wat.map(|wat| {
            server
                .host
                .wasm
                .compile_and_cache("logic", wat.as_bytes())
                .unwrap();
            "logic".to_string()
        });
        server.host.start_simulation(key);
        server
    }

    /// The network thread only; the simulation is not running.
    fn start_network(mut cfg: GameConfig, options: PumpOptions) -> Self {
        cfg.wasm_pooling = false;
        let host = GameHost::boot(cfg).unwrap();
        let udp = MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 1 << 20, 1 << 20, false)
            .unwrap();
        let udp_addr = udp.local_addr();
        let mut ws = MioWsListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        if let Some(tls) = &host.tls {
            ws = ws.with_tls(tls.clone());
        }
        let ws_addr = ws.local_addr();
        let (webrtc, webrtc_rx) = std::sync::mpsc::channel();
        let bus = host.bus.clone();
        let rooms = host.rooms.clone();
        host.supervisor
            .spawn_pinned("cyg-net-mio", 1, move |shutdown| {
                run_mio_udp_pump_with_options(
                    udp,
                    bus,
                    "lobby_room".into(),
                    shutdown,
                    Some(webrtc_rx),
                    Some(ws),
                    Some(rooms),
                    options,
                );
            });
        Self {
            host,
            udp: udp_addr,
            ws: ws_addr,
            webrtc,
        }
    }

    pub(crate) fn connected(&self, room: &str) -> u32 {
        self.host.rooms.get(room).map_or(0, |m| m.connected)
    }

    /// Create `room` and reserve a seat in it, as `/matchmake` does.
    pub(crate) fn ticket(&self, room: &str) -> String {
        let now = engine_bus::clock::mono_ns() / 1_000_000;
        let _ = self.host.rooms.create_room(room, "default", 4, true, now);
        self.host
            .rooms
            .reserve_seat_ticket(room, now, 15_000)
            .unwrap()
            .token
            .to_string()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.host.shutdown();
    }
}

pub(crate) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn strict() -> PumpOptions {
    PumpOptions {
        require_seat_ticket: true,
        ..PumpOptions::default()
    }
}

fn client(addr: SocketAddr) -> ClientState {
    let mut client = ClientState::new();
    client.connect_udp(&addr.to_string()).unwrap();
    client
}

fn next_message(client: &mut ClientState, wanted: &str) -> Vec<u8> {
    let mut found = None;
    wait_until(wanted, || {
        client.poll_net();
        while let Some(event) = client.pop_event() {
            if let ClientEvent::Message { kind, payload } = event
                && kind == wanted
            {
                found = Some(payload);
            }
        }
        found.is_some()
    });
    found.unwrap()
}

/// UDP relay between one client and the server that can drop packets and counts
/// the reliable data frames the server sends.
struct Relay {
    addr: SocketAddr,
    reliable_down: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Relay {
    /// Drops every `drop_every`-th packet in each direction (`0` drops nothing).
    fn start(server: SocketAddr, drop_every: usize) -> Self {
        let front = UdpSocket::bind("127.0.0.1:0").unwrap();
        let back = UdpSocket::bind("127.0.0.1:0").unwrap();
        back.connect(server).unwrap();
        front.set_nonblocking(true).unwrap();
        back.set_nonblocking(true).unwrap();
        let addr = front.local_addr().unwrap();
        let reliable_down = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (counter, stopping) = (reliable_down.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let mut client = None;
            let (mut up, mut down) = (0usize, 0usize);
            while !stopping.load(Ordering::Relaxed) {
                while let Ok((n, from)) = front.recv_from(&mut buf) {
                    client = Some(from);
                    up += 1;
                    if drop_every == 0 || up % drop_every != 0 {
                        let _ = back.send(&buf[..n]);
                    }
                }
                while let Ok(n) = back.recv(&mut buf) {
                    if let Ok((hdr, _)) = decode_frame(&buf[..n])
                        && hdr.opcode == Opcode::Delta as u8
                        && hdr.frame_flags().contains(FrameFlags::RELIABLE)
                    {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                    down += 1;
                    if let Some(to) = client
                        && (drop_every == 0 || down % drop_every != 0)
                    {
                        let _ = front.send_to(&buf[..n], to);
                    }
                }
                std::thread::sleep(Duration::from_micros(300));
            }
        });
        Self {
            addr,
            reliable_down,
            stop,
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

// ─── Findings 1-3: client and server interoperability ────────────────────────

#[test]
fn reliable_acks_work_in_both_directions() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), PumpOptions::default());
    let relay = Relay::start(server.udp, 0);
    let mut client = client(relay.addr);
    assert!(client.send_msg_net("echo", b"hi"));
    assert_eq!(next_message(&mut client, "echo"), b"hi");

    // Long enough for several retransmissions if either ACK were ignored.
    let until = Instant::now() + Duration::from_millis(700);
    while Instant::now() < until {
        client.poll_net();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(client.link.in_flight_count(), 0, "server ACK not understood");
    assert_eq!(
        relay.reliable_down.load(Ordering::Relaxed),
        1,
        "client ACK not understood: server retransmitted"
    );
}

#[test]
fn large_reliable_messages_survive_fragmentation_and_loss() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), PumpOptions::default());
    let relay = Relay::start(server.udp, 5);
    let mut client = client(relay.addr);
    let payload: Vec<u8> = (0..10_000u32).map(|i| (i * 31 % 251) as u8).collect();
    assert!(client.send_msg_net("bulk", &payload));
    assert_eq!(next_message(&mut client, "bulk"), payload);
}

#[test]
fn more_fragments_than_the_ack_window_are_all_delivered() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), PumpOptions::default());
    let relay = Relay::start(server.udp, 7);
    let mut client = client(relay.addr);
    // Roughly 14 fragments per message; four messages exceed the 32-packet window.
    for round in 0..4u8 {
        assert!(client.send_msg_net("bulk", &vec![round; 15_000]));
    }
    let mut seen = std::collections::BTreeSet::new();
    wait_until("four large messages", || {
        client.poll_net();
        while let Some(event) = client.pop_event() {
            if let ClientEvent::Message { payload, .. } = event {
                assert_eq!(payload.len(), 15_000);
                seen.insert(payload[0]);
            }
        }
        seen.len() == 4
    });
}

#[test]
fn long_named_messages_arrive_unaltered() {
    let server = Server::start(GameConfig::default(), Some(ECHO_WAT), PumpOptions::default());
    let mut client = client(server.udp);
    let kind = "a-message-name-well-beyond-twenty-bytes";
    assert!(client.send_msg_net(kind, b"payload that must not be cut or padded"));
    assert_eq!(
        next_message(&mut client, kind),
        b"payload that must not be cut or padded"
    );
}

// ─── Findings 9 and 12: admission control ────────────────────────────────────

#[test]
fn required_tickets_gate_raw_udp() {
    let server = Server::start(GameConfig::default(), None, strict());
    let token = server.ticket("vip");

    let mut stranger = client(server.udp);
    stranger.send_input_net(false, 1, b"let me in");
    let mut forger = client(server.udp);
    forger.join_net("seat-00000000000000000000000000000000");
    forger.send_input_net(false, 1, b"let me in");
    std::thread::sleep(Duration::from_millis(150));
    assert!(server.host.rooms.get("lobby_room").is_none());
    assert_eq!(server.connected("vip"), 0);

    let mut holder = client(server.udp);
    assert!(holder.join_net(&token));
    wait_until("ticket holder to be seated", || {
        holder.poll_net();
        server.connected("vip") == 1
    });
    assert_eq!(server.host.rooms.get("vip").unwrap().reserved_seats, 0);

    let mut replay = client(server.udp);
    replay.join_net(&token);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(server.connected("vip"), 1, "tickets are single use");
}

#[test]
fn join_frame_selects_the_ticket_room_without_the_requirement() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let token = server.ticket("arena_7");
    let mut player = client(server.udp);
    assert!(player.join_net(&token));
    wait_until("player in the ticket room", || {
        player.poll_net();
        server.connected("arena_7") == 1
    });
    assert!(server.host.rooms.get("lobby_room").is_none());
}

#[test]
fn required_tickets_gate_websockets() {
    let server = Server::start(GameConfig::default(), None, strict());
    let token = server.ticket("vip");

    let (mut anonymous, _) = tungstenite::connect(format!("ws://{}/ws/vip", server.ws)).unwrap();
    assert!(
        !matches!(anonymous.read(), Ok(Message::Binary(_))),
        "connection without a ticket must be closed"
    );
    assert_eq!(server.connected("vip"), 0);

    let url = format!("ws://{}/ws/vip?seatToken={token}", server.ws);
    let (_holder, _) = tungstenite::connect(url).unwrap();
    wait_until("ticket holder to be seated", || server.connected("vip") == 1);
}

#[test]
fn websocket_room_names_are_validated() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let url = format!("ws://{}/ws/{}", server.ws, "x".repeat(300));
    let (mut socket, _) = tungstenite::connect(url).unwrap();
    assert!(socket.read().is_err());
    assert_eq!(server.host.rooms.room_count(), 0);
}

#[test]
fn network_thread_never_waits_for_the_simulation() {
    let server = Server::start_network(GameConfig::default(), PumpOptions::default());
    let mut scratch = BytesMut::new();
    let packet = encode_frame(
        Opcode::Input,
        FrameFlags::RELIABLE.bits(),
        1,
        0,
        b"x",
        &mut scratch,
    );
    let sockets: Vec<UdpSocket> = (0..40)
        .map(|_| {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s
        })
        .collect();
    let started = Instant::now();
    for socket in &sockets {
        socket.send_to(&packet, server.udp).unwrap();
    }
    let mut buf = [0u8; 64];
    for socket in &sockets {
        socket.recv_from(&mut buf).expect("ACK");
    }
    // Blocking 25 ms per new peer would need a full second.
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "network thread stalled: {:?}",
        started.elapsed()
    );
}

// ─── Finding 13: slow simulation must not create ghost players ───────────────

#[test]
fn slow_bind_requests_one_seat_and_keeps_early_inputs() {
    let server = Server::start_network(GameConfig::default(), PumpOptions::default());
    let mut player = client(server.udp);
    for i in 0..5u8 {
        player.send_input_net(false, u32::from(i), &[i]);
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(100));
    let mut replies = Vec::new();
    while let Ok(command) = server.host.bus.commands.rx.try_recv() {
        if let SimCommand::BindPeer { reply, .. } = command {
            replies.push(reply);
        }
    }
    assert_eq!(replies.len(), 1, "exactly one bind request per peer");
    let _ = replies.pop().unwrap().send(engine_bus::BindResult::Bound(7));

    let mut received = Vec::new();
    wait_until("queued inputs", || {
        while let Ok(input) = server.host.bus.inputs.rx.try_recv() {
            assert_eq!(input.player_id, 7);
            received.push(input.payload[0]);
        }
        received.len() == 5
    });
    assert_eq!(received, [0, 1, 2, 3, 4]);
}

#[test]
fn ticketed_websocket_survives_a_low_tick_rate() {
    let mut cfg = GameConfig::default();
    cfg.tick_rate = 10;
    let server = Server::start(cfg, Some(ECHO_WAT), strict());
    let token = server.ticket("slow");
    let url = format!("ws://{}/ws/slow?seatToken={token}", server.ws);
    let (mut socket, _) = tungstenite::connect(url).unwrap();
    for _ in 0..3 {
        socket
            .send(Message::Binary(b"\x02\x01\x00echo".to_vec().into()))
            .unwrap();
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(matches!(socket.read(), Ok(Message::Binary(_))));
    assert_eq!(server.connected("slow"), 1);
}

#[test]
fn repeated_bind_returns_the_same_seat() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let first = bind(&server, "twice", "room_a", SeatClaim::Open);
    let second = bind(&server, "twice", "room_a", SeatClaim::Open);
    assert_eq!(first, second);
    assert_eq!(server.connected("room_a"), 1);
}

#[test]
fn vanishing_ticket_holder_releases_its_reservation() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let token = server.ticket("arena");
    let mut state = crate::net::state::NetState::new();
    let key = state.insert_peer("gone".into(), crate::net::PeerRoute::Ws, 0);
    let (room, seat) = crate::net::state::claim_token(&server.host.rooms, &token).unwrap();
    let entry = &mut state.peers[key];
    entry.room_override = Some(room);
    entry.seat = seat;
    state.evict_peer(key, &server.host.bus, None);
    assert_eq!(state.orphaned_reservations, ["arena"]);
}

// ─── Findings 10, 14 and 16 ──────────────────────────────────────────────────

#[test]
fn webrtc_offer_cannot_take_over_another_transport_peer() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let mut victim = client(server.udp);
    victim.send_input_net(false, 1, b"x");
    wait_until("victim seated", || server.connected("lobby_room") == 1);

    let mut state = crate::net::state::NetState::new();
    let udp_id: engine_bus::PeerId = "udp_127.0.0.1:5000".into();
    let udp_key = state.insert_peer(
        udp_id.clone(),
        crate::net::PeerRoute::Udp("127.0.0.1:5000".parse().unwrap()),
        0,
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let (reply, answer) = oneshot::channel();
    let offer = {
        let mut rtc = str0m::Rtc::builder().build(Instant::now());
        let mut api = rtc.sdp_api();
        api.add_channel("reliable".into());
        let (offer, _pending) = api.apply().expect("offer");
        offer.to_sdp_string()
    };
    tx.send(WebRtcControl::Offer {
        peer_id: udp_id.clone(),
        sdp: offer,
        address: None,
        reply,
    })
    .unwrap();
    crate::net::webrtc::drain_webrtc_controls(
        &mut state,
        &Some(rx),
        server.udp,
        None,
        0,
        &server.host.bus,
    );
    answer.recv().unwrap().expect("offer accepted");
    assert!(
        matches!(state.peers[udp_key].route, crate::net::PeerRoute::Udp(_)),
        "an existing peer was rerouted"
    );
    assert_eq!(state.peers.len(), 2);
    drop(server.webrtc.clone());
}

#[test]
fn connection_limit_is_enforced() {
    let options = PumpOptions {
        max_peers: 3,
        ..PumpOptions::default()
    };
    let server = Server::start(GameConfig::default(), None, options);
    let mut clients: Vec<ClientState> = (0..8).map(|_| client(server.udp)).collect();
    for c in &mut clients {
        c.send_input_net(false, 1, b"x");
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(server.connected("lobby_room"), 3);
}

#[test]
fn oversized_websocket_message_closes_the_connection() {
    let server = Server::start(GameConfig::default(), None, PumpOptions::default());
    let (mut socket, _) = tungstenite::connect(format!("ws://{}/ws/big", server.ws)).unwrap();
    wait_until("seated", || server.connected("big") == 1);
    let _ = socket.send(Message::Binary(vec![9u8; 200 * 1024].into()));
    wait_until("oversized sender dropped", || server.connected("big") == 0);
}

#[test]
fn voice_frames_are_rate_limited_per_peer() {
    let mut state = crate::net::state::NetState::with_options(PumpOptions {
        voice_packets_per_sec: 10,
        ..PumpOptions::default()
    });
    let bus = engine_bus::Bus::new(16, 16);
    let key = state.insert_peer("talker".into(), crate::net::PeerRoute::Ws, 0);
    let mut scratch = BytesMut::new();
    let frame = encode_frame(Opcode::Voice, 0, 1, 0, b"opus", &mut scratch);
    std::thread::sleep(Duration::from_millis(5));
    for _ in 0..100 {
        crate::net::pump::push_decoded_input(&bus, &mut state, key, 1, Via::Browser, &frame);
    }
    assert!(state.voice_inbox.len() <= 10, "{}", state.voice_inbox.len());
}

#[test]
fn delta_queue_sheds_load_instead_of_growing_forever() {
    let bus = engine_bus::Bus::new(16, 16);
    let frame = |kind| OutFrame {
        peer_id: "slow".into(),
        kind,
        bytes: bytes::Bytes::new(),
    };
    let soft = engine_bus::bus::global::DELTA_SOFT_LIMIT;
    let hard = engine_bus::bus::global::DELTA_HARD_LIMIT;
    for _ in 0..soft {
        assert!(bus.send_delta(frame(FrameKind::Unreliable)));
    }
    assert!(!bus.send_delta(frame(FrameKind::Unreliable)));
    for _ in soft..hard {
        assert!(bus.send_delta(frame(FrameKind::Reliable)));
    }
    assert!(!bus.send_delta(frame(FrameKind::Reliable)));
    assert_eq!(bus.deltas.rx.len(), hard);
}

// ─── Simulation correctness ──────────────────────────────────────────────────

fn bind(server: &Server, peer: &str, room: &str, seat: SeatClaim) -> i64 {
    let (reply, answer) = oneshot::channel();
    server
        .host
        .bus
        .commands
        .tx
        .send(SimCommand::BindPeer {
            peer_id: peer.into(),
            room: room.into(),
            seat,
            reply,
        })
        .unwrap();
    match answer.recv_timeout(Duration::from_secs(2)).unwrap() {
        engine_bus::BindResult::Bound(id) => id,
        engine_bus::BindResult::Refused(_) => -1,
    }
}

fn drop_peer(server: &Server, peer: &str) {
    server
        .host
        .bus
        .commands
        .tx
        .send(SimCommand::DropPeer {
            peer_id: peer.into(),
        })
        .unwrap();
}

fn input(server: &Server, player_id: i64, payload: &'static [u8]) {
    server.host.bus.inputs.push(InputMsg {
        player_id,
        seq: 1,
        payload: bytes::Bytes::from_static(payload),
        arrival_ns: 0,
        via: Via::NativeUdp,
        command: false,
    });
}

/// Input `[1, pid]` kicks `pid`; `[2, pid]` sends two bytes to `pid`; any drop
/// asks to hold the seat.
pub(crate) const CONTROL_WAT: &str = r#"
    (module
      (import "env" "host_kick_player" (func $kick (param i32)))
      (import "env" "host_send_to" (func $send (param i32 i32 i32 i32)))
      (import "env" "host_allow_reconnection" (func $hold (param i32 i32)))
      (import "env" "host_entity_set_i32" (func $set (param i32 i32 i32 i32)))
      (import "env" "host_entity_flush" (func $flush))
      (memory (export "memory") 1)
      (func (export "alloc") (param i32) (result i32) (i32.const 64))
      (func (export "on_create")
        (call $set (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 42)))
      (func (export "on_input") (param i32 i32 i32)
        (if (i32.eq (i32.load8_u (local.get 1)) (i32.const 1))
          (then (call $kick (i32.load8_u offset=1 (local.get 1)))))
        (if (i32.eq (i32.load8_u (local.get 1)) (i32.const 2))
          (then (call $send (i32.load8_u offset=1 (local.get 1)) (i32.const 1)
                            (local.get 1) (i32.const 2)))))
      (func (export "on_drop") (param i32)
        (call $hold (local.get 0) (i32.const 30)))
      (func (export "on_tick") (param i32 f32) (call $flush))
    )
"#;

fn frames_for(server: &Server, peer: &str, window: Duration) -> Vec<Vec<u8>> {
    let until = Instant::now() + window;
    let mut frames = Vec::new();
    while Instant::now() < until {
        while let Ok(frame) = server.host.bus.deltas.rx.try_recv() {
            if frame.peer_id == peer {
                frames.push(frame.bytes.to_vec());
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    frames
}

/// A server whose outbound frames are read by the test instead of a network thread.
fn sim_only(wat: &str) -> Server {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let host = GameHost::boot(cfg).unwrap();
    host.wasm.compile_and_cache("logic", wat.as_bytes()).unwrap();
    host.start_simulation(Some("logic".into()));
    Server {
        host,
        udp: "127.0.0.1:1".parse().unwrap(),
        ws: "127.0.0.1:1".parse().unwrap(),
        webrtc: std::sync::mpsc::channel().0,
    }
}

#[test]
fn rooms_cannot_kick_or_message_players_of_other_rooms() {
    let server = sim_only(CONTROL_WAT);
    let attacker = bind(&server, "attacker", "room_a", SeatClaim::Open);
    let victim = bind(&server, "victim", "room_b", SeatClaim::Open);
    assert_eq!((attacker, victim), (1, 2));
    frames_for(&server, "victim", Duration::from_millis(100));

    input(&server, attacker, &[2, 2]);
    let leaked = frames_for(&server, "victim", Duration::from_millis(150));
    assert!(!leaked.contains(&vec![2, 2]), "cross-room send");

    input(&server, attacker, &[1, 2]);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(server.connected("room_b"), 1, "cross-room kick");
    assert!(server.host.bus.kicks.rx.try_recv().is_err());
}

#[test]
fn kicked_players_are_disconnected_by_the_network() {
    let server = sim_only(CONTROL_WAT);
    let a = bind(&server, "a", "room_a", SeatClaim::Open);
    let b = bind(&server, "b", "room_a", SeatClaim::Open);
    assert_eq!(b, 2);
    input(&server, a, &[1, 2]);
    let kicked = server
        .host
        .bus
        .kicks
        .rx
        .recv_timeout(Duration::from_secs(2))
        .expect("network told to disconnect");
    assert_eq!(kicked, "b");
    wait_until("seat freed", || server.connected("room_a") == 1);
}

/// A state payload holding `CONTROL_WAT`'s value, followed by when it is from:
/// `[time op][tick][server ms]`.
fn sends_the_value(frame: &Vec<u8>) -> bool {
    frame.first() == Some(&1)
        && frame.len() > 13
        && frame[..frame.len() - 9].ends_with(&42i32.to_le_bytes())
        && frame[frame.len() - 9] == 11
}

#[test]
fn seat_token_resumes_a_held_seat_from_a_new_connection() {
    let server = sim_only(CONTROL_WAT);
    let token = server.ticket("arena");
    let (_, claim) =
        crate::net::state::claim_token(&server.host.rooms, &token).expect("fresh ticket");
    let pid = bind(&server, "ws_1", "arena", claim);
    drop_peer(&server, "ws_1");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(server.connected("arena"), 1, "seat held");
    frames_for(&server, "ws_2", Duration::from_millis(1));

    let (room, claim) =
        crate::net::state::claim_token(&server.host.rooms, &token).expect("held session");
    assert_eq!(room, "arena");
    assert_eq!(bind(&server, "ws_2", "arena", claim), pid);
    assert_eq!(server.connected("arena"), 1);
    let frames = frames_for(&server, "ws_2", Duration::from_millis(100));
    assert!(
        frames.iter().any(sends_the_value),
        "reconnect must resend state: {frames:?}"
    );
}

#[test]
fn held_seat_is_not_leaked_by_a_bind_to_another_room() {
    let server = sim_only(CONTROL_WAT);
    bind(&server, "udp_x", "room_a", SeatClaim::Open);
    let _other = bind(&server, "other", "room_a", SeatClaim::Open);
    drop_peer(&server, "udp_x");
    bind(&server, "udp_x", "room_b", SeatClaim::Open);
    assert_eq!(server.connected("room_a"), 2, "seat is still held");
    // Coming back still works, so the hold was not silently discarded.
    drop_peer(&server, "udp_x");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(bind(&server, "udp_x", "room_b", SeatClaim::Open), 3);
}

#[test]
fn late_joiner_receives_current_state() {
    let server = sim_only(CONTROL_WAT);
    bind(&server, "early", "room_a", SeatClaim::Open);
    frames_for(&server, "early", Duration::from_millis(100));
    bind(&server, "late", "room_a", SeatClaim::Open);
    let frames = frames_for(&server, "late", Duration::from_millis(100));
    assert!(
        frames.iter().any(sends_the_value),
        "no snapshot for the late joiner: {frames:?}"
    );
}

#[test]
fn no_logic_is_spawned_beyond_the_room_limit() {
    let mut cfg = GameConfig::default();
    cfg.max_rooms = 1;
    let server = Server::start(cfg, Some(ECHO_WAT), PumpOptions::default());
    assert!(bind(&server, "a", "first", SeatClaim::Open) > 0);
    assert_eq!(bind(&server, "b", "second", SeatClaim::Open), -1);
    let snapshot = server
        .host
        .bus
        .fetch_snapshot("second", Duration::from_secs(1));
    assert!(snapshot.is_none(), "orphan WASM instance spawned");
}

#[test]
fn repeatedly_trapping_room_is_destroyed() {
    let server = sim_only(
        r#"(module (memory (export "memory") 1)
             (func (export "on_tick") (param i32 f32) unreachable))"#,
    );
    // The room may trap before the reply is even read.
    bind(&server, "a", "doomed", SeatClaim::Open);
    wait_until("room destroyed", || !server.host.rooms.contains("doomed"));
    assert_eq!(
        server.host.bus.kicks.rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        "a"
    );
}

// ─── Matchmaking and operations ──────────────────────────────────────────────

async fn http(addr: SocketAddr, method: &str, path: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

#[tokio::test]
async fn matchmaking_limits_creation_replays_lobby_events_and_exports_ticks() {
    use crate::matchmake::{MatchmakeState, matchmake_router};
    let rooms = Arc::new(engine_manager::RoomRegistry::new(100));
    let telemetry = Arc::new(engine_manager::TickTelemetry::new());
    telemetry.record_us(250);
    let state = MatchmakeState::new(rooms, 4, 1)
        .with_create_limit(0, 2)
        .with_telemetry(telemetry);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = matchmake_router(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let long = format!("/matchmake/create/{}", "r".repeat(100));
    assert_eq!(http(addr, "POST", &long).await.0, 400);
    assert_eq!(http(addr, "POST", "/matchmake/create/one").await.0, 200);
    assert_eq!(http(addr, "POST", "/matchmake/create/two").await.0, 200);
    assert_eq!(http(addr, "POST", "/matchmake/create/three").await.0, 429);
    // Joining an existing room is not a creation.
    assert_eq!(http(addr, "POST", "/matchmake/joinOrCreate/one").await.0, 200);

    let (status, body) = http(addr, "GET", "/matchmake/lobby/events?since=0").await;
    assert_eq!(status, 200);
    assert!(body.contains("\"seq\":1") && body.contains("one"), "{body}");
    let (_, body) = http(addr, "GET", "/matchmake/lobby/events?since=1").await;
    assert!(body.contains("\"seq\":2") && body.contains("two"), "{body}");

    let (_, metrics) = http(addr, "GET", "/metrics").await;
    assert!(metrics.contains("cyg_ticks_total 1"), "{metrics}");
}

#[test]
fn invalid_bind_addresses_are_rejected() {
    use crate::host::resolve_bind;
    assert!(resolve_bind("not-an-address", 1).is_err());
    assert!(resolve_bind("::", 1).unwrap().is_ipv6());
    assert!(resolve_bind("localhost", 1).unwrap().ip().is_loopback());
}
