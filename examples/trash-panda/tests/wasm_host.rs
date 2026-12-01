//! Builds the room for `wasm32-unknown-unknown`, loads it into the real Wasmtime host (`engine-wasm`) and
//! plays a two-player round through it: join, snapshots, input frames, typed messages, a dropped
//! connection, and the countdown to GO.

use std::path::Path;
use std::process::Command;

use engine_config::GameConfig;
use engine_sdk::{CygInput, CygMessage};
use engine_wasm::{WasmRoom, WasmRuntime};
use trash_panda_room::msg::{ClientMsg, ServerMsg};
use trash_panda_sim::predict::Cmd;

fn frame(mx: i8, mz: i8, aim: f32, buttons: u8) -> Vec<u8> {
    Cmd::Frame { mx, mz, throttle: 0, steer: 0, aim, pitch: 0, buttons, weapon: 1 }.encode_input()
}

/// A client → server typed message the way the SDK frames it.
fn message(m: &ClientMsg) -> Vec<u8> {
    engine_sdk::encode_message(engine_sdk::messages::BIN_MSG_KIND, &m.encode_bin())
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn build_wasm(features: &[&str]) -> Vec<u8> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let target = std::env::temp_dir().join(format!("trash_panda_room_target{}", features.join("_")));
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"]).arg(&manifest).arg("--target-dir").arg(&target);
    if !features.is_empty() {
        cmd.args(["--features", &features.join(",")]);
    }
    let status = cmd.env_remove("RUSTFLAGS").env_remove("CARGO_ENCODED_RUSTFLAGS").status().expect("run cargo");
    assert!(status.success(), "room build failed (is wasm32-unknown-unknown installed?)");
    std::fs::read(target.join("wasm32-unknown-unknown/release/trash_panda_room.wasm")).expect("room wasm")
}

fn room(wasm: &[u8], name: &str) -> (WasmRuntime, WasmRoom) {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let module = rt.compile_and_cache(name, wasm).expect("compile");
    let room = WasmRoom::instantiate(&rt, &module, "town-test", 1, 16).expect("instantiate");
    (rt, room)
}

fn tick(room: &mut WasmRoom, n: &mut i32) {
    *n += 1;
    room.set_server_time(*n, 1000 * (*n as u64) / 30);
    room.call_on_tick(*n, 1.0 / 30.0).unwrap();
}

#[test]
fn town_room_compiles_to_wasm_and_plays_a_round_in_the_host() {
    let wasm = build_wasm(&[]);
    let (_rt, mut room) = room(&wasm, "trash-panda");
    room.call_on_create().unwrap();
    room.set_join_data(1, r#"{"name":"Alice","look":0}"#);
    room.set_join_data(2, r#"{"name":"Bob"}"#);
    room.call_on_join(1).unwrap();
    room.call_on_join(2).unwrap();
    let join = room.take_outbound();
    for p in [1, 2] {
        assert!(join.iter().any(|m| m.target_player == Some(p)), "on_join snapshots raccoon {p} to its client");
    }
    // the schema (every synced field's wire id) went out with the join
    let schema = room.schema_descriptor().expect("schema");
    assert!(contains(schema, b"stench") && contains(schema, b"lid_off") && contains(schema, b"zr1"));

    // 400 ticks (13 s): a countdown of five seconds, then GO; every tick carries a frame per player
    let mut n = 0;
    let mut seen = Vec::new();
    for i in 0..400 {
        for p in [1, 2] {
            room.call_on_command(p, (i + 1) as u32, &frame(if p == 1 { 100 } else { -100 }, 0, 0.5, if i % 20 == 0 { 1 } else { 0 }), 0.0).unwrap();
        }
        tick(&mut room, &mut n);
        seen.extend(room.take_outbound());
    }
    assert!(!seen.is_empty(), "the stepped raccoons are synced");
    let round = |event: u8, number: u16| ServerMsg::Round { event, number, winner: -1, name: String::new() }.encode_bin();
    assert!(seen.iter().any(|m| contains(&m.data, &round(1, 1))), "the countdown was announced");
    let go = ServerMsg::Round { event: 2, number: 1, winner: -1, name: String::new() }.encode_bin();
    assert!(seen.iter().any(|m| contains(&m.data, &go)), "GO!");
    // secret entities are only ever targeted, never broadcast to the room
    assert!(seen.iter().any(|m| m.target_player == Some(1)) && seen.iter().any(|m| m.target_player == Some(2)));

    // typed client messages, garbage and strangers never trap the guest
    for m in [ClientMsg::Honk, ClientMsg::Taunt, ClientMsg::Spectate { target: 2 }, ClientMsg::Gull { on: true }] {
        room.call_on_input(1, &message(&m)).unwrap();
    }
    room.call_on_input(1, &[0, 1]).unwrap();
    room.call_on_input(1, &[]).unwrap();
    room.call_on_input(1, &message(&ClientMsg::Spectate { target: 99 })).unwrap();
    room.call_on_input(99, &frame(1, 1, 0.0, 0)).unwrap();
    room.call_on_command(1, 7, &[0xff; 64], 0.0).unwrap();
    for _ in 0..3 {
        tick(&mut room, &mut n);
    }

    // a dropped connection holds its seat for 20 s, then comes back
    room.call_on_drop(2).unwrap();
    assert_eq!(room.take_reconnect_window(2), Some(20));
    tick(&mut room, &mut n);
    room.call_on_reconnect(2).unwrap();
    let back = room.take_outbound();
    assert!(back.iter().any(|m| m.target_player == Some(2)), "a reconnecting client is sent its world again");
    room.call_on_leave(1, true).unwrap();
    for _ in 0..30 {
        tick(&mut room, &mut n);
    }
    room.call_on_leave(2, false).unwrap();
    room.call_on_dispose().unwrap();
}

#[test]
fn the_guest_stays_inside_its_memory_budget_over_a_long_round() {
    let wasm = build_wasm(&[]);
    let (_rt, mut room) = room(&wasm, "trash-panda-mem");
    room.call_on_create().unwrap();
    for p in 1..=8 {
        room.call_on_join(p).unwrap();
    }
    let mut n = 0;
    for i in 0..600 {
        for p in 1..=8 {
            room.call_on_command(p, (i + 1) as u32, &frame(((p * 37 + i) % 200 - 100) as i8, ((p * 91 + i) % 200 - 100) as i8, (i as f32) * 0.1, if i % 7 == 0 { 1 } else { 0 }), 0.0).unwrap();
        }
        tick(&mut room, &mut n);
        let _ = room.take_outbound();
    }
    let mem = room.snapshot_memory().len();
    assert!(mem < 64 * 1024 * 1024, "{mem} bytes of guest memory (wasm_max_memory_mb = 64)");
}

/// `ClientMsg::Dbg*` by hand (variant index, then little-endian fields): the test crate is built without `dev`.
mod dbg {
    pub fn envelope(body: Vec<u8>) -> Vec<u8> {
        engine_sdk::encode_message(engine_sdk::messages::BIN_MSG_KIND, &body)
    }
    pub fn tp(x: f32, z: f32, y: f32, yaw: f32, with_yaw: bool) -> Vec<u8> {
        let mut b = vec![4];
        for v in [x, z, y, yaw] {
            b.extend(v.to_le_bytes());
        }
        b.push(u8::from(with_yaw));
        envelope(b)
    }
    pub fn zoomies(s: f32) -> Vec<u8> {
        let mut b = vec![6];
        b.extend(s.to_le_bytes());
        envelope(b)
    }
    pub fn hp(hp: i32) -> Vec<u8> {
        let mut b = vec![7];
        b.extend(hp.to_le_bytes());
        envelope(b)
    }
    pub fn ammo(w: i32, n: i32) -> Vec<u8> {
        let mut b = vec![8];
        b.extend(w.to_le_bytes());
        b.extend(n.to_le_bytes());
        envelope(b)
    }
    pub fn garbage() -> Vec<u8> {
        envelope(vec![9])
    }
    pub fn ko() -> Vec<u8> {
        envelope(vec![10])
    }
    pub fn gull() -> Vec<u8> {
        envelope(vec![11])
    }
    pub fn sewer(i: i32) -> Vec<u8> {
        let mut b = vec![12];
        b.extend(i.to_le_bytes());
        envelope(b)
    }
    pub fn round(phase: i32, skip: f32) -> Vec<u8> {
        let mut b = vec![13];
        b.extend(phase.to_le_bytes());
        b.extend(skip.to_le_bytes());
        envelope(b)
    }
}

fn run_dbg(wasm: &[u8], name: &str) -> Vec<engine_wasm::OutboundDelta> {
    let (_rt, mut room) = room(wasm, name);
    room.call_on_create().unwrap();
    room.call_on_join(1).unwrap();
    let _ = room.take_outbound();
    for m in [dbg::hp(5), dbg::tp(10.0, 20.0, 0.0, 0.0, false), dbg::ammo(1, 99), dbg::zoomies(3.0), dbg::round(1, 0.0), dbg::ko(), dbg::gull(), dbg::sewer(3), dbg::garbage()] {
        room.call_on_input(1, &m).unwrap();
    }
    let mut n = 0;
    let mut out = Vec::new();
    for _ in 0..5 {
        tick(&mut room, &mut n);
        out.extend(room.take_outbound());
    }
    out
}

#[test]
fn dev_builds_route_the_debug_messages_and_release_builds_ignore_them() {
    let countdown = ServerMsg::Round { event: 1, number: 1, winner: -1, name: String::new() }.encode_bin();
    let out = run_dbg(&build_wasm(&["dev"]), "trash-panda-dev");
    assert!(!out.is_empty());
    assert!(out.iter().any(|m| contains(&m.data, &countdown)), "dbg_round started the countdown");
    let out = run_dbg(&build_wasm(&[]), "trash-panda-prod");
    assert!(!out.iter().any(|m| contains(&m.data, &countdown)), "a production client can't drive the round");
}
