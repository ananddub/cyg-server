//! Numbered player commands over a lossy link, through the real server.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use cyg_client::interpolation::FieldRule;
use cyg_client::{ClientEvent, ClientState};
use engine_config::GameConfig;
use smol_str::SmolStr;

use crate::review_tests::Server;
use crate::rtt_tests::slow_udp;
use crate::udp_session_tests::{CLIENT_BEAT, Player, options, policy};

/// Reports every command it runs: message `c` = `[number u32][tick u32][byte u8]`.
const COMMAND_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (memory (export "memory") 2)
      (global $tick (mut i32) (i32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_tick") (param i32 f32) (global.set $tick (local.get 0)))
      (func (export "on_command") (param i32 i32 i32 i32)
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 99))
        (i32.store (i32.const 4) (local.get 1))
        ;; Commands run before the tick that follows.
        (i32.store (i32.const 8) (i32.add (global.get $tick) (i32.const 1)))
        (i32.store8 (i32.const 12) (i32.load8_u (local.get 2)))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 13)))
    )
"#;

/// Drops three command frames in a row out of every ten on the way to the server.
fn losing_commands(server: SocketAddr) -> SocketAddr {
    let front = UdpSocket::bind("127.0.0.1:0").unwrap();
    let up = UdpSocket::bind("127.0.0.1:0").unwrap();
    up.connect(server).unwrap();
    for socket in [&front, &up] {
        socket.set_nonblocking(true).unwrap();
    }
    let address = front.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut client = None;
        let mut commands = 0u32;
        let mut buf = [0u8; 2048];
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            while let Ok((n, from)) = front.recv_from(&mut buf) {
                client = Some(from);
                if buf[0] == 11 {
                    commands += 1;
                    if (3..6).contains(&(commands % 10)) {
                        continue;
                    }
                }
                let _ = up.send(&buf[..n]);
            }
            while let Ok(n) = up.recv(&mut buf) {
                if let Some(client) = client {
                    let _ = front.send_to(&buf[..n], client);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    address
}

struct Run {
    /// `(number, tick, byte)` of every command the room ran.
    ran: Vec<(u32, u32, u8)>,
    /// `(number, tick)` of every acknowledgement.
    acked: Vec<(u32, u32)>,
    pending: usize,
}

/// Send 120 commands at 60 a second over the lossy link, then a few more so the
/// last ones are repeated.
fn play(redundancy: usize) -> Run {
    let server = Server::start(GameConfig::default(), Some(COMMAND_WAT), options());
    let address = losing_commands(server.udp);
    let token = server.ticket("den");
    let mut client = ClientState::new();
    client.set_command_redundancy(redundancy);
    client
        .join_udp(&address.to_string(), &token, policy(), CLIENT_BEAT)
        .unwrap();
    let mut player = Player {
        client,
        events: Vec::new(),
    };
    player.player_id();

    let started = Instant::now();
    for i in 1..=140u32 {
        assert_eq!(player.client.send_command_net(&[i as u8]), Some(i));
        // A steady clock, whatever each pass costs.
        let due = started + Duration::from_micros(16_667) * i;
        while Instant::now() < due {
            player.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    player.poll_for(Duration::from_millis(400));

    let mut run = Run {
        ran: Vec::new(),
        acked: Vec::new(),
        pending: player.client.pending_commands().len(),
    };
    for event in &player.events {
        match event {
            ClientEvent::Message { kind, payload } if kind == "c" => {
                let word = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().unwrap());
                run.ran.push((word(0), word(4), payload[8]));
            }
            ClientEvent::CommandAck { number, tick } => run.acked.push((*number, *tick)),
            _ => {}
        }
    }
    run
}

#[test]
fn repeated_commands_survive_loss_and_run_once_in_order() {
    let run = play(6);
    let numbers: Vec<u32> = run
        .ran
        .iter()
        .map(|&(n, ..)| n)
        .filter(|&n| n <= 120)
        .collect();
    assert_eq!(numbers, (1..=120).collect::<Vec<_>>());
    assert!(run.ran.iter().all(|&(n, _, byte)| byte == n as u8));
    // No tick runs more than the catch-up limit.
    for &(_, tick, _) in &run.ran {
        assert!(run.ran.iter().filter(|r| r.1 == tick).count() <= 4);
    }
    // Each acknowledgement names a command run by the tick it gives.
    assert!(!run.acked.is_empty());
    for &(number, tick) in &run.acked {
        let ran_at = run.ran.iter().find(|r| r.0 == number).map(|r| r.1);
        assert_eq!(ran_at, Some(tick), "acknowledged {number} at tick {tick}");
    }
    assert!(run.acked.last().unwrap().0 > 120);
    assert!(run.pending < 10, "{} still pending", run.pending);
}

#[test]
fn without_repeats_the_same_link_loses_commands() {
    let run = play(1);
    let arrived = run.ran.iter().filter(|r| r.0 <= 120).count();
    assert!((70..100).contains(&arrived), "{arrived} of 120 arrived");
}

/// Entity 1's `x` moves by each command's byte, but never past a wall at 100.
const WALL_WAT: &str = r#"
    (module
      (import "env" "host_register_schema" (func $schema (param i32 i32)))
      (import "env" "host_entity_set_f32" (func $set (param i32 i32 i32 f32)))
      (import "env" "host_entity_flush" (func $flush))
      (memory (export "memory") 2)
      (data (i32.const 128) "0:2:x")
      (global $x (mut f32) (f32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_create")
        (call $schema (i32.const 128) (i32.const 5))
        (call $set (i32.const 1) (i32.const 0) (i32.const 1) (f32.const 0)))
      (func (export "on_command") (param i32 i32 i32 i32)
        (global.set $x (f32.min (f32.const 100)
          (f32.add (global.get $x)
            (f32.convert_i32_u (i32.load8_u (local.get 2))))))
        (call $set (i32.const 1) (i32.const 0) (i32.const 1) (global.get $x)))
      (func (export "on_tick") (param i32 f32) (call $flush))
    )
"#;

/// The client's copy of the movement, knowing nothing of the wall.
fn walk(values: &mut [f32], command: &[u8]) {
    values[0] += f32::from(command[0]);
}

#[test]
fn a_native_prediction_holds_under_latency_and_yields_to_the_server() {
    let server = Server::start(GameConfig::default(), Some(WALL_WAT), options());
    let link = slow_udp(server.udp, Arc::new(AtomicU64::new(75)));
    let token = server.ticket("den");
    let mut client = ClientState::new();
    client
        .join_udp(&link.to_string(), &token, policy(), CLIENT_BEAT)
        .unwrap();
    let mut player = Player {
        client,
        events: Vec::new(),
    };
    player.player_id();
    player
        .client
        .predict(1, vec![(SmolStr::new("x"), FieldRule::default())]);
    player.poll_for(Duration::from_millis(300));

    let mut drawn = Vec::new();
    let mut waiting = 0;
    let play =
        |player: &mut Player, distance: u8, count: u32, check: &mut dyn FnMut(&mut Player, u32)| {
            let started = Instant::now();
            for i in 1..=count {
                player
                    .client
                    .send_predicted_command_net(&[distance], walk)
                    .unwrap();
                let due = started + Duration::from_micros(16_667) * i;
                while Instant::now() < due {
                    player.poll();
                    std::thread::sleep(Duration::from_millis(1));
                }
                check(player, i);
            }
        };

    // Free movement: right at once, and nothing ever has to be corrected.
    play(&mut player, 1, 60, &mut |player, i| {
        assert!(player.client.predicted_view(0.0, 1e-9, walk, &mut drawn));
        assert_eq!(player.client.predicted(), Some(&[i as f32][..]));
        assert_eq!(drawn, [i as f32], "corrected after command {i}");
        waiting = waiting.max(player.client.pending_commands().len());
    });
    assert!(waiting >= 8, "only {waiting} commands were ever unanswered");

    // Into the wall: the prediction runs past it, then agrees with the server.
    let mut furthest = 0.0f32;
    play(&mut player, 3, 30, &mut |player, _| {
        player.client.replay_prediction(walk);
        furthest = furthest.max(player.client.predicted().unwrap()[0]);
    });
    assert!(furthest > 100.0, "never ran ahead: {furthest}");
    // Keep sending, so that the last commands are surely delivered.
    play(&mut player, 0, 40, &mut |_, _| {});
    player.client.replay_prediction(walk);
    assert_eq!(player.client.predicted(), Some(&[100.0][..]));
    assert_eq!(player.client.get_f32(1, "x"), Some(100.0));
}
