//! Deterministic network-chaos simulation of the numbered-command path.
//!
//! Hosts run under [`turmoil`] (virtual time, simulated latency/jitter/loss/partitions);
//! `proptest` draws the chaos schedules. The server side is the *real* components the
//! sim loop is made of — [`CommandQueue`] (jitter buffer), a [`WasmRoom`] running a WAT
//! counter room, `decode_commands` — wired the way `sim.rs` wires them (commands run before
//! the tick, acknowledgement after the state). The client is the real
//! [`cyg_client::ClientState`].
//!
//! Two channels, as on WebRTC: state of the predicted entity goes *unreliably* (UDP link:
//! loss, reordering, duplicates, partitions) and the rest of it plus the command
//! acknowledgements go *reliably* (an ordered TCP link that may be held and released).
//!
//! Asserted:
//! * convergence after chaos and partitions,
//! * exactly-once, in-order execution of commands (6x redundancy, duplicates, reordering),
//! * the reliable/unreliable split (`feed_datagram_on`): a tick is never taken from its
//!   reliable half alone,
//! * the clock-sync invariant, also when the server ran long before the room was created.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cyg_client::core::{
    ClientEvent, ClientState, OP_TIME, OP_UPSERT, OPCODE_DELTA, TAG_COMMAND_ACK, TAG_PONG,
    TAG_SCHEMA, TAG_STATE,
};
use cyg_client::interpolation::FieldRule;
use engine_config::GameConfig;
use engine_server::testkit::CommandQueue;
use engine_wasm::{WasmRoom, WasmRuntime};
use engine_webrtc_protocol::state::kind;
use engine_webrtc_protocol::{Opcode, decode_commands, decode_frame};
use proptest::prelude::*;
use rand::SeedableRng;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use turmoil::net::{TcpListener, TcpStream, UdpSocket};

const TICK_MS: u64 = 16;
const ENTITY: i32 = 1;
const UDP_PORT: u16 = 9000;
const REL_PORT: u16 = 9001;
/// Command frames a player may send per second (`tick_rate * 2 + 60` at 60 Hz, as in `sim.rs`).
const FRAMES_PER_SEC: u32 = 180;

/// A counter room: every command adds its first byte and reports
/// `[number u32][tick u32][counter i32][clock_ms f64]` (the tick that follows the command) as message `c`.
const ROOM_WAT: &str = r#"
    (module
      (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
      (import "env" "host_clock_ms" (func $clock (result f64)))
      (memory (export "memory") 2)
      (global $tick (mut i32) (i32.const 0))
      (global $counter (mut i32) (i32.const 0))
      (func (export "alloc") (param i32) (result i32) (i32.const 1024))
      (func (export "on_tick") (param i32 f32) (global.set $tick (local.get 0)))
      (func (export "on_command") (param i32 i32 i32 i32)
        (global.set $counter (i32.add (global.get $counter) (i32.load8_u (local.get 2))))
        (i32.store8 (i32.const 0) (i32.const 2))
        (i32.store16 (i32.const 1) (i32.const 1))
        (i32.store8 (i32.const 3) (i32.const 99))
        (i32.store (i32.const 4) (local.get 1))
        (i32.store (i32.const 8) (i32.add (global.get $tick) (i32.const 1)))
        (i32.store (i32.const 12) (global.get $counter))
        (f64.store (i32.const 16) (call $clock))
        (call $bcast (i32.const 1) (i32.const 0) (i32.const 24)))
    )
"#;

// ---------------------------------------------------------------------------------------
// what a run is asked to endure
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Chaos {
    seed: u64,
    /// One-way latency is `min_ms ..= min_ms + jitter_ms` (a wide band reorders packets).
    min_ms: u64,
    jitter_ms: u64,
    /// Independent loss of each datagram on the unreliable link.
    loss: f64,
    /// Bit `i` set: command frame `i` (and server state frame of tick `i`) is sent twice.
    dup_mask: u64,
    /// `(gap before, length)` of each unreliable-link partition, in milliseconds.
    partitions: Vec<(u64, u64)>,
    /// The same for holds of the reliable link: messages wait, then arrive in order.
    holds: Vec<(u64, u64)>,
    commands: u32,
    redundancy: usize,
    /// Server clock (ms) when the sim starts: uptime before the room is created.
    uptime_ms: u64,
}

impl Chaos {
    fn calm() -> Self {
        Self {
            seed: 1,
            min_ms: 10,
            jitter_ms: 0,
            loss: 0.0,
            dup_mask: 0,
            partitions: vec![],
            holds: vec![],
            commands: 60,
            redundancy: 6,
            uptime_ms: 0,
        }
    }
}

fn windows() -> impl Strategy<Value = Vec<(u64, u64)>> {
    prop::collection::vec((60u64..500, 20u64..64), 0..3)
}

fn chaos() -> impl Strategy<Value = Chaos> {
    let uptime = prop_oneof![
        Just(0u64),
        1u64..10_000_000,
        ((1u64 << 32) - 3_000)..((1u64 << 32) + 3_000),
        (1u64 << 33)..(1u64 << 34),
    ];
    (
        any::<u64>(),
        (5u64..50, 0u64..120),
        0.0f64..0.10,
        any::<u64>(),
        (windows(), prop::collection::vec((60u64..500, 40u64..400), 0..3)),
        (20u32..100, 1usize..=8),
        uptime,
    )
        .prop_map(
            |(seed, (min_ms, jitter_ms), loss, dup_mask, (partitions, holds), (commands, redundancy), uptime_ms)| {
                Chaos { seed, min_ms, jitter_ms, loss, dup_mask, partitions, holds, commands, redundancy, uptime_ms }
            },
        )
}

/// Byte of command `number` (what the room adds to its counter).
fn byte_of(number: u32) -> u8 {
    (number * 7 % 5 + 1) as u8
}

// ---------------------------------------------------------------------------------------
// what a run reports
// ---------------------------------------------------------------------------------------

#[derive(Debug, Default)]
struct Report {
    // server
    /// Number, event index of its first arrival, per command number.
    first_arrival: BTreeMap<u32, u64>,
    arrivals: u64,
    /// `(number, tick, byte, counter, guest clock_ms, server now_ms, event index)` per command run.
    ran: Vec<Ran>,
    acks_sent: Vec<u32>,
    /// Server clock (ms) of each tick.
    tick_clock: BTreeMap<u32, u64>,
    clock_at_create: f64,
    uptime_at_create: u64,
    counter: i32,
    // client
    finished: bool,
    client_acks: Vec<(u32, u32)>,
    pending: usize,
    last_ack: Option<u32>,
    final_n: Option<f32>,
    final_m: Option<f32>,
    adopted: Vec<(f32, f32)>,
    predicted: Option<[f32; 2]>,
    server_values: Option<[f32; 2]>,
    /// `(client now ms, estimated server ms)` samples once the clock is known.
    clock_samples: Vec<(f64, f64)>,
    state_time: Option<(u32, f64)>,
}

#[derive(Debug, Clone)]
struct Ran {
    number: u32,
    tick: u32,
    counter: i32,
    guest_clock: f64,
    now_ms: u64,
    event: u64,
}

type Shared = Arc<Mutex<Report>>;
type Outbox = Arc<Mutex<Vec<Vec<u8>>>>;

fn elapsed_ms() -> u64 {
    turmoil::elapsed().as_millis() as u64
}

fn server_clock(cfg: &Chaos) -> u64 {
    cfg.uptime_ms + elapsed_ms()
}

// ---------------------------------------------------------------------------------------
// wire helpers (server side)
// ---------------------------------------------------------------------------------------

fn state_frame(tick: u32, server_ms: u32, fields: &[(u8, f32)]) -> Vec<u8> {
    let mut p = vec![TAG_STATE];
    for &(field, value) in fields {
        p.push(OP_UPSERT);
        p.extend(ENTITY.to_le_bytes());
        p.push(field);
        p.push(kind::F32);
        p.extend(value.to_le_bytes());
    }
    p.push(OP_TIME);
    p.extend((tick as i32).to_le_bytes());
    p.extend(server_ms.to_le_bytes());
    p
}

fn frame(flags: u8, seq: u16, payload: &[u8]) -> Vec<u8> {
    ClientState::encode_frame(OPCODE_DELTA, flags, seq, 0, payload).to_vec()
}

fn make_room(cfg: &GameConfig) -> WasmRoom {
    let rt = WasmRuntime::new(cfg).expect("runtime");
    let module = rt.compile_and_cache("chaos", ROOM_WAT.as_bytes()).expect("compile");
    WasmRoom::instantiate(&rt, &module, "chaos-room", 1, 64).expect("instantiate")
}

// ---------------------------------------------------------------------------------------
// the server host: queue + wasm room, wired like `sim.rs`
// ---------------------------------------------------------------------------------------

async fn server_main(cfg: Chaos, rep: Shared, outbox: Outbox) -> Result<(), Box<dyn Error>> {
    let udp = UdpSocket::bind(("0.0.0.0", UDP_PORT)).await?;
    let mut game_cfg = GameConfig::default();
    game_cfg.wasm_pooling = false;
    let mut room = make_room(&game_cfg);
    // as `ensure_room_spawned`: the room clock is the server's from its first line, however long the
    // server ran before this room existed.
    let created_at = server_clock(&cfg);
    room.set_server_time(0, created_at);
    {
        let mut r = rep.lock().unwrap();
        r.clock_at_create = room.host().clock_ms;
        r.uptime_at_create = created_at;
    }
    outbox.lock().unwrap().push(frame(1, 0, &[&[TAG_SCHEMA][..], b"0:2:n,1:2:m"].concat()));

    let mut queue = CommandQueue::new();
    let mut peer = None;
    let mut buf = [0u8; 2048];
    let mut tick: u32 = 0;
    let mut seq: u16 = 1;
    let mut counter: i32 = 0;
    let mut last_sent_counter = -1;
    let mut event: u64 = 0;
    let mut interval = tokio::time::interval(Duration::from_millis(TICK_MS));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                tick += 1;
                let now_ms = server_clock(&cfg);
                room.set_server_time(tick as i32, now_ms);
                let mut processed = None;
                for command in queue.take_tick() {
                    room.call_on_command(1, command.seq as u32, &command.data, 0.0)?;
                    processed = Some(command.seq as u32);
                }
                room.call_on_tick(tick as i32, 0.016)?;
                for delta in room.take_outbound() {
                    let d = &delta.data;
                    let word = |at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
                    event += 1;
                    counter = word(12) as i32;
                    rep.lock().unwrap().ran.push(Ran {
                        number: word(4),
                        tick: word(8),
                        counter,
                        guest_clock: f64::from_le_bytes(d[16..24].try_into().unwrap()),
                        now_ms,
                        event,
                    });
                }
                {
                    let mut r = rep.lock().unwrap();
                    r.tick_clock.insert(tick, now_ms);
                    r.counter = counter;
                }
                // State of the tick: the predicted entity's `n` unreliably, its `m` reliably (as a
                // flag that flips on landing would travel), then the acknowledgement behind both.
                if counter != last_sent_counter || tick % 4 == 0 {
                    last_sent_counter = counter;
                    let value = counter as f32;
                    let unreliable = frame(0, seq, &state_frame(tick, now_ms as u32, &[(0, value)]));
                    let reliable = frame(1, seq.wrapping_add(1), &state_frame(tick, now_ms as u32, &[(1, value)]));
                    seq = seq.wrapping_add(2).max(1);
                    if let Some(peer) = peer {
                        let copies = 1 + usize::from(cfg.dup_mask >> (tick % 64) & 1 == 1);
                        for _ in 0..copies {
                            let _ = udp.send_to(&unreliable, peer).await;
                        }
                    }
                    outbox.lock().unwrap().push(reliable);
                }
                if let Some(number) = processed {
                    let mut ack = vec![TAG_COMMAND_ACK];
                    ack.extend(number.to_le_bytes());
                    ack.extend(tick.to_le_bytes());
                    outbox.lock().unwrap().push(frame(1, 0, &ack));
                    rep.lock().unwrap().acks_sent.push(number);
                }
            }
            received = udp.recv_from(&mut buf) => {
                let (n, from) = received?;
                peer = Some(from);
                let Ok((hdr, body)) = decode_frame(&buf[..n]) else { continue };
                match hdr.opcode() {
                    Ok(Opcode::Command) => {
                        if !queue.allow_frame(elapsed_ms(), FRAMES_PER_SEC) {
                            continue;
                        }
                        for (number, data) in decode_commands(body).unwrap_or_default() {
                            event += 1;
                            let mut r = rep.lock().unwrap();
                            r.arrivals += 1;
                            r.first_arrival.entry(number).or_insert(event);
                            drop(r);
                            queue.push(number, elapsed_ms() as f64, data);
                        }
                    }
                    Ok(Opcode::Ping) if body.len() == 4 || body.len() == 6 => {
                        let mut pong = vec![TAG_PONG];
                        pong.extend(&body[..4]);
                        pong.extend((server_clock(&cfg) as u32).to_le_bytes());
                        let _ = udp.send_to(&frame(0, 0, &pong), from).await;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The reliable link: an ordered byte stream carrying `[len u16][frame]`.
async fn reliable_main(outbox: Outbox) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(("0.0.0.0", REL_PORT)).await?;
    let (mut stream, _) = listener.accept().await?;
    loop {
        let batch: Vec<Vec<u8>> = std::mem::take(&mut *outbox.lock().unwrap());
        for f in batch {
            let mut bytes = (f.len() as u16).to_le_bytes().to_vec();
            bytes.extend(f);
            stream.write_all(&bytes).await?;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

// ---------------------------------------------------------------------------------------
// the client host
// ---------------------------------------------------------------------------------------

async fn client_main(cfg: Chaos, rep: Shared) -> Result<(), Box<dyn Error>> {
    let udp = UdpSocket::bind(("0.0.0.0", 0)).await?;
    let (mut read, _write) = TcpStream::connect(("rel", REL_PORT)).await?.into_split();
    let (tx, mut rel_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        loop {
            let mut len = [0u8; 2];
            if read.read_exact(&mut len).await.is_err() {
                break;
            }
            let mut f = vec![0u8; u16::from_le_bytes(len) as usize];
            if read.read_exact(&mut f).await.is_err() || tx.send(f).is_err() {
                break;
            }
        }
    });
    // Outages arrive on the schedule, on whichever link they are drawn for.
    for (links, windows) in [(("cli", "srv"), cfg.partitions.clone()), (("cli", "rel"), cfg.holds.clone())] {
        tokio::spawn(async move {
            let (a, b) = links;
            for (gap, len) in windows {
                tokio::time::sleep(Duration::from_millis(gap)).await;
                if a == "cli" && b == "srv" {
                    turmoil::partition(a, b);
                } else {
                    turmoil::hold(a, b);
                }
                tokio::time::sleep(Duration::from_millis(len)).await;
                if b == "srv" {
                    turmoil::repair(a, b);
                } else {
                    turmoil::release(a, b);
                }
            }
        });
    }

    let mut st = ClientState::new();
    st.set_command_redundancy(cfg.redundancy);
    st.predict(ENTITY, vec![("n".into(), FieldRule::default()), ("m".into(), FieldRule::default())]);
    udp.send_to(&st.encode_join("seat"), ("srv", UDP_PORT)).await?;

    let mut sent = 0u32;
    let mut revision = 0u32;
    let mut predicted: Option<[f32; 2]> = None;
    let mut finish_at: Option<u64> = None;
    let mut adopted = Vec::new();
    let mut clock_samples = Vec::new();
    let mut acks = Vec::new();
    let mut buf = [0u8; 2048];
    let mut interval = tokio::time::interval(Duration::from_millis(TICK_MS));
    let mut frame_index = 0u64;
    let finished = loop {
        let fed;
        tokio::select! {
            _ = interval.tick() => {
                let now = elapsed_ms();
                st.set_time(now as f64);
                if sent < cfg.commands {
                    sent += 1;
                    let byte = byte_of(sent);
                    let packet = st.command(&[byte]).unwrap();
                    if let Some(p) = predicted.as_mut() {
                        p[0] += f32::from(byte);
                        p[1] += f32::from(byte);
                    }
                    let copies = 1 + usize::from(cfg.dup_mask >> (frame_index % 64) & 1 == 1);
                    frame_index += 1;
                    for _ in 0..copies {
                        udp.send_to(&packet, ("srv", UDP_PORT)).await?;
                    }
                }
                if let Some(packet) = st.resend_commands(now as f64) {
                    udp.send_to(&packet, ("srv", UDP_PORT)).await?;
                }
                if let Some(packet) = st.clock_ping(now as f64) {
                    udp.send_to(&packet, ("srv", UDP_PORT)).await?;
                }
                if let Some(estimate) = st.server_time(now as f64) {
                    clock_samples.push((now as f64, estimate));
                }
                fed = true;
            }
            received = udp.recv_from(&mut buf) => {
                let (n, _) = received?;
                let now = elapsed_ms();
                st.set_time(now as f64);
                st.feed_datagram_on(&buf[..n], now, false);
                fed = true;
            }
            Some(f) = rel_rx.recv() => {
                let now = elapsed_ms();
                st.set_time(now as f64);
                st.feed_datagram_on(&f, now, true);
                fed = true;
            }
        }
        if fed {
            while let Some(event) = st.pop_event() {
                if let ClientEvent::CommandAck { number, tick } = event {
                    acks.push((number, tick));
                }
            }
            if let Some((server, rev)) = st.prediction_server() {
                if rev != revision {
                    revision = rev;
                    adopted.push((server[0], server[1]));
                    // the app's replay: the server's values with the unacknowledged commands on top
                    let extra: f32 = st.pending_commands().map(|(_, d)| f32::from(d[0])).sum();
                    predicted = Some([server[0] + extra, server[1] + extra]);
                }
            }
        }
        let done = sent == cfg.commands && st.command_ack().is_some_and(|(n, _)| n == cfg.commands);
        if done && finish_at.is_none() {
            finish_at = Some(elapsed_ms() + 800);
        }
        match finish_at {
            Some(at) if elapsed_ms() >= at => break true,
            _ if elapsed_ms() > 30_000 => break false,
            _ => {}
        }
    };
    let mut r = rep.lock().unwrap();
    r.finished = finished;
    r.client_acks = acks;
    r.pending = st.pending_commands().len();
    r.last_ack = st.command_ack().map(|(n, _)| n);
    r.final_n = st.get_f32(ENTITY, "n");
    r.final_m = st.get_f32(ENTITY, "m");
    r.adopted = adopted;
    r.predicted = predicted;
    r.server_values = st.prediction_server().map(|(v, _)| [v[0], v[1]]);
    r.clock_samples = clock_samples;
    r.state_time = st.state_time();
    Ok(())
}

// ---------------------------------------------------------------------------------------
// run one simulation
// ---------------------------------------------------------------------------------------

fn run(cfg: &Chaos) -> Report {
    let report: Shared = Arc::default();
    let outbox: Outbox = Arc::default();
    let mut sim = turmoil::Builder::new()
        .simulation_duration(Duration::from_secs(60))
        .tcp_capacity(1 << 16)
        .udp_capacity(1 << 12)
        .min_message_latency(Duration::from_millis(cfg.min_ms))
        .max_message_latency(Duration::from_millis(cfg.min_ms + cfg.jitter_ms))
        .build_with_rng(Box::new(rand::rngs::SmallRng::seed_from_u64(cfg.seed)));
    {
        let (cfg, report, outbox) = (cfg.clone(), report.clone(), outbox.clone());
        sim.host("srv", move || server_main(cfg.clone(), report.clone(), outbox.clone()));
    }
    {
        let outbox = outbox.clone();
        sim.host("rel", move || reliable_main(outbox.clone()));
    }
    {
        let (cfg, report) = (cfg.clone(), report.clone());
        sim.client("cli", client_main(cfg, report));
    }
    // Loss only on the unreliable link (the reliable one is TCP: a failed link would break it).
    sim.set_link_fail_rate("cli", "srv", cfg.loss);
    sim.run().expect("simulation");
    std::mem::take(&mut *report.lock().unwrap())
}

// ---------------------------------------------------------------------------------------
// the invariants
// ---------------------------------------------------------------------------------------

fn check(cfg: &Chaos, r: &Report) -> Result<(), TestCaseError> {
    let n = cfg.commands;
    prop_assert!(r.finished, "client never saw command {n} acknowledged: {:?}", r.last_ack);

    // --- exactly once, in order ---
    let numbers: Vec<u32> = r.ran.iter().map(|c| c.number).collect();
    prop_assert!(numbers.windows(2).all(|w| w[0] < w[1]), "ran twice or out of order: {numbers:?}");
    prop_assert!(numbers.iter().all(|&c| (1..=n).contains(&c)), "ran a command never sent: {numbers:?}");
    // the room's counter is the running sum of exactly the commands it ran
    let mut sum = 0i32;
    for c in &r.ran {
        sum += i32::from(byte_of(c.number));
        prop_assert_eq!(c.counter, sum, "counter after command {}", c.number);
    }
    prop_assert_eq!(r.counter, sum);
    // A command may be skipped only if it had not arrived by the time a later one ran (the
    // queue gives up on a missing number after a few ticks); one that had arrived must have run.
    for number in 1..=n {
        if numbers.contains(&number) {
            continue;
        }
        let skipped_late = r.first_arrival.get(&number).is_none_or(|&arrived| {
            r.ran.iter().any(|c| c.number > number && c.event < arrived)
        });
        prop_assert!(skipped_late, "command {number} arrived in time but never ran");
    }
    // every acknowledgement names a command that ran, and the client saw exactly those
    for ack in &r.acks_sent {
        prop_assert!(numbers.contains(ack), "acknowledged {ack}, which never ran");
    }
    prop_assert!(r.acks_sent.windows(2).all(|w| w[0] < w[1]));
    for &(number, tick) in &r.client_acks {
        let ran = r.ran.iter().find(|c| c.number == number);
        prop_assert_eq!(ran.map(|c| c.tick), Some(tick), "ack {} names a different tick", number);
    }
    prop_assert!(r.client_acks.windows(2).all(|w| w[0].0 <= w[1].0), "acks went backwards");
    prop_assert_eq!(r.client_acks.len(), r.acks_sent.len(), "the reliable link lost an ack");

    // --- convergence ---
    prop_assert_eq!(r.last_ack, Some(n));
    prop_assert_eq!(r.pending, 0, "commands still waiting");
    let want = r.counter as f32;
    prop_assert_eq!(r.final_n, Some(want), "n did not converge");
    prop_assert_eq!(r.final_m, Some(want), "m did not converge");
    prop_assert_eq!(r.server_values, Some([want, want]), "the prediction's server values did not converge");
    prop_assert_eq!(r.predicted, Some([want, want]), "the prediction did not converge");
    // the server's values only ever step forward, each one a state the server was in
    let states: BTreeSet<i32> = std::iter::once(0).chain(r.ran.iter().map(|c| c.counter)).collect();
    // (from the first whole state on: before it a field may have no stamped value at or before the
    // acknowledged tick, and the first late frame corrects the guess — see the test below)
    let warm = r.adopted.iter().position(|&(a, b)| a == b).unwrap_or(0);
    for pair in r.adopted[warm..].windows(2) {
        prop_assert!(pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1, "adopted values stepped back: {:?}", r.adopted);
    }
    for &(a, b) in &r.adopted {
        prop_assert!(states.contains(&(a as i32)) && states.contains(&(b as i32)), "adopted a state that never was: {a}/{b}");
    }

    // --- clock ---
    prop_assert!(r.uptime_at_create >= cfg.uptime_ms);
    prop_assert_eq!(r.clock_at_create, r.uptime_at_create as f64, "room clock at creation is not the server clock");
    for c in &r.ran {
        prop_assert_eq!(c.guest_clock, c.now_ms as f64, "guest clock_ms vs server clock at tick {}", c.tick);
        prop_assert!(c.now_ms >= cfg.uptime_ms, "room clock restarted from zero");
    }
    // the clock clients estimate is the one stamped on state, up to the half round-trip asymmetry
    let tolerance = cfg.jitter_ms as f64 / 2.0 + 3.0;
    for &(now, estimate) in &r.clock_samples {
        let truth = (cfg.uptime_ms as f64 + now).rem_euclid(4294967296.0);
        let mut off = (estimate - truth).rem_euclid(4294967296.0);
        if off > 2147483648.0 {
            off -= 4294967296.0;
        }
        prop_assert!(off.abs() <= tolerance, "clock estimate off by {off} ms (> {tolerance}) at {now}");
    }
    prop_assert!(!r.clock_samples.is_empty(), "the clock never synced");
    if let Some((tick, ms)) = r.state_time {
        let stamped = r.tick_clock.get(&tick).copied().expect("stamped tick never ran");
        prop_assert_eq!(ms.rem_euclid(4294967296.0), (stamped % (1 << 32)) as f64, "state stamp vs server clock");
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    /// Latency, jitter, loss, reordering, duplicates, partitions of both links: commands run
    /// once and in order, and everything converges.
    #[test]
    fn chaos_schedules_converge_and_run_commands_exactly_once(cfg in chaos()) {
        let report = run(&cfg);
        check(&cfg, &report)?;
    }
}

#[test]
fn six_fold_redundancy_with_duplicates_and_reordering_runs_each_command_once() {
    let cfg = Chaos { jitter_ms: 90, dup_mask: u64::MAX, commands: 100, ..Chaos::calm() };
    let r = run(&cfg);
    check(&cfg, &r).unwrap();
    // nothing lost, so every command runs, though each one arrived many times
    assert_eq!(r.ran.iter().map(|c| c.number).collect::<Vec<_>>(), (1..=100).collect::<Vec<_>>());
    assert!(r.arrivals > 3 * 100, "only {} arrivals: the repeats never reached the server", r.arrivals);
}

#[test]
fn a_partition_longer_than_the_redundancy_skips_commands_but_never_repeats_or_diverges() {
    // ~40 commands vanish: the frame after the heal repeats only the latest six, so the queue
    // gives up on the rest. Those are skipped for good, never run twice, and the client still
    // converges on what the server did.
    let cfg = Chaos {
        partitions: vec![(300, 700)],
        commands: 100,
        jitter_ms: 20,
        ..Chaos::calm()
    };
    let r = run(&cfg);
    check(&cfg, &r).unwrap();
    assert!(r.ran.len() < 100, "the partition cost nothing?");
    assert!(r.ran.len() >= 50);
}

#[test]
fn held_reliable_link_delays_acks_but_loses_nothing() {
    let cfg = Chaos { holds: vec![(200, 600)], commands: 80, jitter_ms: 30, ..Chaos::calm() };
    let r = run(&cfg);
    check(&cfg, &r).unwrap();
    assert_eq!(r.ran.len(), 80);
}

#[test]
fn clock_is_the_servers_when_the_server_ran_long_before_the_room() {
    for uptime_ms in [1, 90_061_000, (1u64 << 32) - 500, (1u64 << 32) + 12_345, 3 << 33] {
        let cfg = Chaos { uptime_ms, commands: 20, jitter_ms: 40, ..Chaos::calm() };
        let r = run(&cfg);
        check(&cfg, &r).unwrap();
        assert!(r.clock_at_create >= uptime_ms as f64);
        assert!(r.ran.iter().all(|c| c.guest_clock == c.now_ms as f64));
    }
}

// ---------------------------------------------------------------------------------------
// reliable vs unreliable split (`feed_datagram_on`), without the network
// ---------------------------------------------------------------------------------------

fn client() -> ClientState {
    let mut c = ClientState::new();
    c.feed_packet(&[&[TAG_SCHEMA][..], b"0:2:n,1:2:m"].concat());
    c.predict(ENTITY, vec![("n".into(), FieldRule::default()), ("m".into(), FieldRule::default())]);
    c
}

fn unreliable(tick: u32, v: f32) -> Vec<u8> {
    frame(0, 1, &state_frame(tick, tick * 16, &[(0, v)]))
}

fn reliable(tick: u32, v: f32) -> Vec<u8> {
    frame(1, 1, &state_frame(tick, tick * 16, &[(1, v)]))
}

fn ack(number: u32, tick: u32) -> Vec<u8> {
    let mut p = vec![TAG_COMMAND_ACK];
    p.extend(number.to_le_bytes());
    p.extend(tick.to_le_bytes());
    frame(1, 1, &p)
}

#[test]
fn a_tick_is_not_taken_from_its_reliable_half_alone() {
    let mut c = client();
    // tick 1 is whole
    c.feed_datagram_on(&unreliable(1, 10.0), 0, false);
    c.feed_datagram_on(&reliable(1, 10.0), 0, true);
    c.command(&[1]);
    c.command(&[1]);
    c.feed_datagram_on(&ack(1, 1), 0, true);
    assert_eq!(c.prediction_server().map(|(v, _)| v.to_vec()), Some(vec![10.0, 10.0]));
    // tick 2: the reliable half and its acknowledgement land first
    c.feed_datagram_on(&reliable(2, 20.0), 1, true);
    c.feed_datagram_on(&ack(2, 2), 1, true);
    assert_eq!(
        c.prediction_server().map(|(v, _)| v.to_vec()),
        Some(vec![10.0, 10.0]),
        "took the state of tick 2 with its position still behind it"
    );
    assert_eq!(c.pending_commands().len(), 1, "the command was forgotten before its tick was whole");
    // its unreliable half seals it
    c.feed_datagram_on(&unreliable(2, 20.0), 2, false);
    assert_eq!(c.prediction_server().map(|(v, _)| v.to_vec()), Some(vec![20.0, 20.0]));
    assert_eq!(c.pending_commands().len(), 0);
    // the same bytes delivered on the other path change ordering metadata only
    let mut d = client();
    d.feed_datagram_on(&unreliable(1, 10.0), 0, true);
    assert_eq!(d.get_f32(ENTITY, "n"), Some(10.0));
}

/// One delivery step of a schedule.
#[derive(Debug, Clone)]
enum Step {
    /// The next item of the reliable stream (state `m` of a tick, then its acknowledgement).
    Reliable,
    /// The `i`-th (mod pool) undelivered unreliable frame, or a repeat of a delivered one.
    Unreliable(u8, bool),
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec(
        prop_oneof![
            3 => Just(Step::Reliable),
            3 => (any::<u8>(), any::<bool>()).prop_map(|(i, repeat)| Step::Unreliable(i, repeat)),
        ],
        0..120,
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, failure_persistence: None, ..ProptestConfig::default() })]

    /// Any interleaving of the unreliable frames (reordered, repeated) against the ordered
    /// reliable stream: an acknowledged tick is adopted whole, or — only when later unreliable
    /// frames prove it was overtaken — never from its reliable half alone; with everything
    /// delivered the prediction ends on the last tick.
    #[test]
    fn tick_sealing_holds_for_any_interleaving(ticks in 3u32..24, schedule in steps()) {
        let value = |t: u32| (t * 3) as f32;
        let mut c = client();
        for _ in 0..ticks {
            c.command(&[1]);
        }
        let mut reliable_items: std::collections::VecDeque<Vec<u8>> = (1..=ticks)
            .flat_map(|t| [reliable(t, value(t)), ack(t, t)])
            .collect();
        let mut pool: Vec<u32> = (1..=ticks).collect();
        let mut delivered: BTreeSet<u32> = BTreeSet::new();
        let mut revision = 0;
        let mut apply = |c: &mut ClientState, delivered: &BTreeSet<u32>| -> Result<(), TestCaseError> {
            if let Some((v, rev)) = c.prediction_server() {
                if rev != revision {
                    revision = rev;
                    let tick_of_m = (v[1] / 3.0) as u32;
                    if v[0] != v[1] {
                        // its unreliable half is missing: allowed only once a later tick's frame
                        // proves it overtaken
                        prop_assert!(
                            delivered.iter().any(|&t| t >= tick_of_m + 2),
                            "adopted n={} m={} with only {delivered:?} delivered", v[0], v[1]
                        );
                    }
                }
            }
            Ok(())
        };
        for step in &schedule {
            match step {
                Step::Reliable => {
                    if let Some(f) = reliable_items.pop_front() {
                        c.feed_datagram_on(&f, 0, true);
                    }
                }
                Step::Unreliable(i, repeat) => {
                    if *repeat && !delivered.is_empty() {
                        let t = *delivered.iter().nth(*i as usize % delivered.len()).unwrap();
                        c.feed_datagram_on(&unreliable(t, value(t)), 0, false);
                    } else if !pool.is_empty() {
                        let t = pool.remove(*i as usize % pool.len());
                        delivered.insert(t);
                        c.feed_datagram_on(&unreliable(t, value(t)), 0, false);
                    }
                }
            }
            apply(&mut c, &delivered)?;
        }
        // everything else arrives
        for t in pool.drain(..) {
            delivered.insert(t);
            c.feed_datagram_on(&unreliable(t, value(t)), 0, false);
            apply(&mut c, &delivered)?;
        }
        for f in reliable_items.drain(..) {
            c.feed_datagram_on(&f, 0, true);
            apply(&mut c, &delivered)?;
        }
        let last = value(ticks);
        prop_assert_eq!(c.prediction_server().map(|(v, _)| v.to_vec()), Some(vec![last, last]));
        prop_assert_eq!(c.pending_commands().len(), 0);
    }
}

/// A schedule that lost the first state frames of the entity (found by the property above): the
/// first adoption has no stamped value at or before its tick for `n`, so it is corrected by the
/// late frame. Everything still converges and runs once.
#[test]
fn losing_the_first_frames_of_the_entity_still_converges() {
    let cfg = Chaos {
        seed: 15974546015362243370,
        min_ms: 30,
        jitter_ms: 100,
        loss: 0.045202354588768395,
        dup_mask: 7479878580476312130,
        commands: 20,
        redundancy: 1,
        ..Chaos::calm()
    };
    check(&cfg, &run(&cfg)).unwrap();
}

// ---------------------------------------------------------------------------------------
// lock-using concurrency: net threads feeding the bus while the sim thread drains it
// ---------------------------------------------------------------------------------------

mod interleavings {
    use super::*;
    use engine_bus::{Bus, InputMsg, Via};
    use engine_webrtc_protocol::encode_commands;
    use std::collections::HashMap;

    /// Two net threads (one per player) push 3-fold redundant command frames to the bus while
    /// the sim thread drains it into per-player queues and ticks: whatever the interleaving,
    /// each player's commands run exactly once, in order, and none is dropped on the way.
    #[test]
    fn shuttle_net_threads_and_sim_thread_run_each_command_once() {
        shuttle::check_random(
            || {
                const COMMANDS: u32 = 8;
                let bus = Bus::new(128, 128);
                let producers: Vec<_> = (1..=2i64)
                    .map(|player| {
                        let bus = bus.clone();
                        shuttle::thread::spawn(move || {
                            for last in 1..=COMMANDS {
                                let first = last.saturating_sub(2).max(1);
                                let data: Vec<[u8; 1]> = (first..=last).map(|n| [n as u8]).collect();
                                let mut body = Vec::new();
                                encode_commands(&mut body, first, data.iter().map(|d| &d[..]));
                                bus.inputs.push(InputMsg {
                                    player_id: player,
                                    seq: last as u16,
                                    payload: body.into(),
                                    arrival_ns: 0,
                                    via: Via::NativeUdp,
                                    command: true,
                                });
                                shuttle::thread::yield_now();
                            }
                        })
                    })
                    .collect();

                let mut queues: HashMap<i64, CommandQueue> = HashMap::new();
                let mut ran: HashMap<i64, Vec<u64>> = HashMap::new();
                let mut step = |bus: &Bus| {
                    while let Ok(input) = bus.inputs.rx.try_recv() {
                        let queue = queues.entry(input.player_id).or_insert_with(CommandQueue::new);
                        for (number, data) in decode_commands(&input.payload).unwrap() {
                            queue.push(number, 0.0, data);
                        }
                    }
                    for (player, queue) in &mut queues {
                        ran.entry(*player).or_default().extend(queue.take_tick().iter().map(|c| c.seq));
                    }
                };
                for _ in 0..12 {
                    step(&bus);
                    shuttle::thread::yield_now();
                }
                for p in producers {
                    p.join().unwrap();
                }
                for _ in 0..4 * COMMANDS {
                    step(&bus);
                }
                assert_eq!(bus.inputs.dropped(), 0);
                for player in 1..=2i64 {
                    let want: Vec<u64> = (1..=u64::from(COMMANDS)).collect();
                    assert_eq!(ran.get(&player), Some(&want), "player {player}");
                }
            },
            200,
        );
    }
}
