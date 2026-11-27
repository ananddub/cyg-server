//! Regression tests for review findings in the WASM host and guest SDKs.

use std::path::{Path, PathBuf};
use std::process::Command;

use engine_config::GameConfig;

use crate::{MAX_OUTBOUND_MESSAGES, WasmRoom, WasmRuntime};

fn room_from(cfg: &GameConfig, wasm: &[u8]) -> WasmRoom {
    let rt = WasmRuntime::new(cfg).expect("runtime");
    let module = rt.compile_and_cache("review", wasm).expect("compile");
    WasmRoom::instantiate(&rt, &module, "review-room", 1, 64).expect("instantiate")
}

fn plain_config() -> GameConfig {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg
}

#[test]
fn guest_cannot_make_the_host_allocate_beyond_its_memory() {
    let wat = r#"
        (module
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (memory (export "memory") 1)
          (func (export "on_tick") (param i32 f32)
            (call $bcast (i32.const 0) (i32.const 0) (i32.const 0x7fffffff))
            (call $bcast (i32.const 0) (i32.const 65000) (i32.const 4096))
            (call $bcast (i32.const 0) (i32.const 0) (i32.const 4))
          )
        )
    "#;
    let mut room = room_from(&plain_config(), wat.as_bytes());
    room.call_on_tick(1, 0.016).expect("tick");
    let out = room.take_outbound();
    assert_eq!(out.len(), 1, "out-of-range reads must be refused");
    assert_eq!(out[0].data.len(), 4);
}

#[test]
fn outbound_queue_is_bounded_per_tick() {
    let wat = r#"
        (module
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (memory (export "memory") 1)
          (func (export "on_tick") (param i32 f32)
            (local $i i32)
            (loop $again
              (call $bcast (i32.const 0) (i32.const 0) (i32.const 1))
              (local.set $i (i32.add (local.get $i) (i32.const 1)))
              (br_if $again (i32.lt_u (local.get $i) (i32.const 20000)))
            )
          )
        )
    "#;
    let mut room = room_from(&plain_config(), wat.as_bytes());
    room.call_on_tick(1, 0.016).expect("tick");
    assert_eq!(room.take_outbound().len(), MAX_OUTBOUND_MESSAGES);
    // The budget resets once the host drained the queue.
    room.call_on_tick(2, 0.016).expect("tick");
    assert_eq!(room.take_outbound().len(), MAX_OUTBOUND_MESSAGES);
}

/// Entity 5, field 0 = i32 77 (unreliable), set once at creation, flushed every tick.
const SYNC_WAT: &str = r#"
    (module
      (import "env" "host_entity_set_i32" (func $set (param i32 i32 i32 i32)))
      (import "env" "host_entity_flush" (func $flush))
      (memory (export "memory") 1)
      (func (export "on_create")
        (call $set (i32.const 5) (i32.const 0) (i32.const 0) (i32.const 77)))
      (func (export "on_tick") (param i32 f32) (call $flush))
    )
"#;

const ENTITY_5_IS_77: [u8; 11] = [1, 5, 0, 0, 0, 0, 1, 77, 0, 0, 0];

#[test]
fn late_joiner_snapshot_contains_unchanged_fields() {
    let mut room = room_from(&plain_config(), SYNC_WAT.as_bytes());
    room.call_on_create().unwrap();
    room.set_server_time(1, 5_000);
    room.call_on_tick(1, 0.016).unwrap();
    // Changes say when they are from: `[time op][tick][server ms]`.
    let sent = room.take_outbound();
    assert_eq!(sent[0].data[1..12], ENTITY_5_IS_77);
    assert_eq!(sent[0].data[12..], [11, 1, 0, 0, 0, 0x88, 0x13, 0, 0]);

    room.set_server_time(2, 5_017);
    let snapshot = room.state_snapshot(1);
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[1], [crate::TAG_SYNC_END]);
    assert_eq!(snapshot[0][0], 0x01);
    assert_eq!(snapshot[0][1..12], ENTITY_5_IS_77);
    assert_eq!(snapshot[0][12..], [11, 2, 0, 0, 0, 0x99, 0x13, 0, 0]);
}

#[test]
fn unchanged_unreliable_fields_are_repeated_periodically() {
    let mut room = room_from(&plain_config(), SYNC_WAT.as_bytes());
    room.call_on_create().unwrap();
    let mut sends = 0;
    for tick in 1..=130 {
        room.call_on_tick(tick, 0.016).unwrap();
        sends += room.take_outbound().len();
    }
    // The first change plus a repeat every 60 flushes.
    assert_eq!(sends, 3);
}

#[test]
fn physics_step_honours_dt_and_positions_are_readable() {
    let wat = r#"
        (module
          (import "env" "host_physics_spawn_body" (func $spawn (param i32 i32 f32 f32 f32) (result i32)))
          (import "env" "host_physics_step" (func $step (param f32)))
          (import "env" "host_physics_position" (func $pos (param i32 i32) (result i32)))
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (memory (export "memory") 1)
          (func (export "on_tick") (param i32 f32)
            (drop (call $spawn (i32.const 3) (i32.const 1) (f32.const 2.5) (f32.const -4) (f32.const 1)))
            (call $step (local.get 1))
            (drop (call $pos (i32.const 3) (i32.const 16)))
            (call $bcast (i32.const 1) (i32.const 16) (i32.const 8))
          )
        )
    "#;
    let mut cfg = plain_config();
    cfg.features.physics_2d = true;
    let mut room = room_from(&cfg, wat.as_bytes());
    room.call_on_tick(1, 0.0078125).unwrap();
    let dt = room.host().physics2d.as_ref().unwrap().integration_parameters.dt;
    assert_eq!(dt, 0.0078125);
    let out = room.take_outbound();
    assert_eq!(out[0].data[0..4], 2.5f32.to_le_bytes());
    assert_eq!(out[0].data[4..8], (-4.0f32).to_le_bytes());
}

fn sdk_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/server/assemblyscript")
        .canonicalize()
        .expect("SDK directory")
}

/// Compile an entry file with the SDK's own compiler; `None` if it is not installed.
fn compile_as(entry: &str, out: &str) -> Option<Vec<u8>> {
    let asc = sdk_dir().join("node_modules/.bin/asc");
    if !asc.exists() {
        eprintln!("skipped: run `npm install` in sdk/server/assemblyscript");
        return None;
    }
    let out = std::env::temp_dir().join(format!("{out}_{}.wasm", std::process::id()));
    let status = Command::new(asc)
        .current_dir(sdk_dir())
        .args([entry, "--outFile"])
        .arg(&out)
        .args(["--runtime", "incremental", "--optimize"])
        .args(["--transform", "./transform.mjs"])
        .status()
        .expect("run asc");
    assert!(status.success(), "asc failed for {entry}");
    let bytes = std::fs::read(&out).expect("read wasm");
    let _ = std::fs::remove_file(out);
    Some(bytes)
}

#[test]
fn assemblyscript_room_survives_sustained_input() {
    let Some(wasm) = compile_as("example.ts", "cyg_as_soak") else {
        return;
    };
    let mut cfg = plain_config();
    cfg.wasm_max_memory_mb = 2;
    let mut room = room_from(&cfg, &wasm);
    room.call_on_create().unwrap();
    room.call_on_join(1).unwrap();
    let mut input = vec![0x02, 4, 0];
    input.extend_from_slice(b"move");
    input.extend_from_slice(&[0u8; 512]);
    // About 100 MB of input through a 2 MB guest.
    for i in 0..200_000u32 {
        if let Err(err) = room.call_on_input(1, &input) {
            panic!("guest ran out of memory after {i} inputs: {err}");
        }
        if i % 64 == 0 {
            room.call_on_tick(i as i32, 0.016).unwrap();
            room.take_outbound();
        }
    }
}

#[test]
fn transform_gives_every_synced_field_a_unique_registered_id() {
    let dir = sdk_dir().join("build");
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("review_schema.ts");
    std::fs::write(
        &entry,
        r#"
import { Client, Room, Schema, schema, t, type } from "../cyg";

const Player = schema({ x: t.number(), hp: t.int32() });
const Bullet = schema({ x: t.number(), speed: t.number() });

class Door extends Schema {
  @type("bool") open: bool = false;
}

export class ReviewRoom extends Room {}
"#,
    )
    .unwrap();
    let Some(wasm) = compile_as("build/review_schema.ts", "cyg_as_schema") else {
        return;
    };
    let room = room_from(&plain_config(), &wasm);
    let descriptor = String::from_utf8(
        room.schema_descriptor()
            .expect("descriptor registered")
            .to_vec(),
    )
    .unwrap();
    let mut ids = Vec::new();
    let mut names = Vec::new();
    for part in descriptor.split(',') {
        let mut fields = part.split(':');
        ids.push(fields.next().unwrap());
        fields.next();
        names.push(fields.next().unwrap());
    }
    // `asconfig.json` also pulls in `example.ts`, which contributes `y`.
    for expected in ["hp", "open", "speed", "x"] {
        assert!(names.contains(&expected), "{expected} missing: {descriptor}");
    }
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "ids must be unique: {descriptor}");
    let _ = std::fs::remove_file(entry);
}

#[test]
fn rust_guest_builds_and_can_hold_a_seat() {
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust_guest");
    let target = std::env::temp_dir().join("cyg_rust_guest_target");
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
        .arg("--manifest-path")
        .arg(guest.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .expect("run cargo");
    assert!(
        status.success(),
        "guest build failed (is the wasm32-unknown-unknown target installed?)"
    );
    let wasm = std::fs::read(target.join("wasm32-unknown-unknown/release/rust_guest.wasm"))
        .expect("guest wasm");
    let mut config = plain_config();
    config.features.rewind = true;
    let mut room = room_from(&config, &wasm);
    room.call_on_create().unwrap();
    // Hit queries through the Rust SDK.
    room.call_on_input(1, b"range").unwrap();
    assert_eq!(
        String::from_utf8_lossy(&room.take_outbound()[0].data),
        "10:7@4.0 10:7@3.5 wall@1.4/-1.4 10@4.0 11@2.0,10@4.0 ray=false cleared=11:7@2.0"
    );
    room.call_on_input(1, b"hello").unwrap();
    assert_eq!(room.take_outbound()[0].data, b"hello");
    room.call_on_drop(1).unwrap();
    assert_eq!(room.take_reconnect_window(1), Some(15));

    assert!(room.call_on_auth(1).unwrap());
    room.set_join_data(2, r#"{"options":{"name":"forbidden"},"auth":null}"#);
    assert!(!room.call_on_auth(2).unwrap());
    room.call_on_webhook(9, 200, b"hi").unwrap();
    assert_eq!(room.take_outbound()[0].data, [9, 200, b'h', b'i']);
}

#[test]
fn a_command_is_compensated_for_the_time_it_waited() {
    // `on_command` broadcasts where entity 1, at x = tick, is rewound to.
    let wat = r#"
        (module
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (import "env" "host_rewind_record" (func $record (param i32 f32 f32 f32)))
          (import "env" "host_rewind_at_rtt"
            (func $rewound (param i32 i32 f32 i32) (result i32)))
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) (i32.const 512))
          (func (export "on_tick") (param i32 f32)
            (call $record (i32.const 1) (f32.convert_i32_s (local.get 0))
              (f32.const 0) (f32.const 0)))
          (func (export "on_command") (param i32 i32 i32 i32)
            (drop (call $rewound (i32.const 1) (local.get 0) (f32.const 100) (i32.const 0)))
            (call $bcast (i32.const 1) (i32.const 0) (i32.const 4))))
    "#;
    let mut config = plain_config();
    config.features.rewind = true;
    let mut room = room_from(&config, wat.as_bytes());
    for tick in 1..=60 {
        room.call_on_tick(tick, 0.01).unwrap();
    }
    let mut rewound = |waited_ms: f32| {
        room.call_on_command(1, 1, b"x", waited_ms).unwrap();
        let sent = room.take_outbound();
        f32::from_le_bytes(sent[0].data[..4].try_into().unwrap())
    };
    // 100 ticks a second: 100 ms of waiting is ten ticks.
    assert_eq!(rewound(0.0), 60.0);
    assert_eq!(rewound(100.0), 50.0);
    // The limit on rewinding still applies, and the wait does not linger.
    assert_eq!(rewound(10_000.0), 10.0);
    assert_eq!(rewound(0.0), 60.0);
}
