use super::*;
use engine_config::GameConfig;
use std::sync::Arc;
use std::time::Duration;

fn guest_wat() -> Vec<u8> {
    wat::parse_str(
        r#"
        (module
          (import "env" "host_log" (func $host_log (param i32 i32)))
          (import "env" "host_send_delta" (func $host_send_delta (param i32 i32)))
          (import "env" "host_random_u32" (func $host_random_u32 (result i32)))

          (memory (export "memory") 1 4)
          (data (i32.const 0) "hello-wasm")
          (data (i32.const 16) "\01\02\03\04")

          (func (export "alloc") (param $len i32) (result i32)
            (i32.const 1024)
          )

          (func (export "on_create")
            (call $host_log (i32.const 0) (i32.const 10))
          )

          (func (export "on_tick") (param $tick i32) (param $dt f32)
            (drop (call $host_random_u32))
            (i32.store (i32.const 64) (local.get $tick))
            (call $host_send_delta (i32.const 16) (i32.const 4))
          )

          (func (export "on_input") (param $pid i32) (param $ptr i32) (param $len i32)
            (call $host_send_delta (local.get $ptr) (local.get $len))
          )

          (func (export "read_tick") (result i32)
            (i32.load (i32.const 64))
          )
        )
        "#,
    )
    .expect("valid WAT")
}

#[test]
fn wasm_room_lifecycle_host_log_and_delta() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false; // portable test without large mmap pool
    let rt = WasmRuntime::new(&cfg).unwrap();
    let module = rt.compile_and_cache("game_v1", &guest_wat()).unwrap();

    // Cached module reuse
    assert!(rt.get_module("game_v1").is_some());

    let mut room = WasmRoom::instantiate(&rt, &module, "room_1", 42, 4).unwrap();
    room.call_on_create().unwrap();
    assert_eq!(room.logs(), &["hello-wasm"]);

    room.call_on_tick(10, 0.016).unwrap();
    room.call_on_input(1, &[9, 8, 7]).unwrap();

    let deltas = room.take_deltas();
    assert_eq!(deltas.len(), 2);
    assert_eq!(deltas[0], vec![1, 2, 3, 4]);
    assert_eq!(deltas[1], vec![9, 8, 7]);
}

#[test]
fn wasm_memory_snapshot_and_hibernation_restore() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    let module = rt.compile_and_cache("snap_game", &guest_wat()).unwrap();
    let mut room = WasmRoom::instantiate(&rt, &module, "room_snap", 1, 4).unwrap();

    room.call_on_tick(100, 0.016).unwrap();
    let snap = room.snapshot_memory();

    // Overwrite state at tick 200
    room.call_on_tick(200, 0.016).unwrap();
    assert_ne!(room.snapshot_memory(), snap);

    // Restore back to tick 100 snapshot
    room.restore_memory(&snap).unwrap();
    assert_eq!(room.snapshot_memory(), snap);
}

#[test]
fn wasm_epoch_watchdog_traps_infinite_loop() {
    let infinite_wat = wat::parse_str(
        r#"
        (module
          (memory (export "memory") 1)
          (func (export "on_tick") (param i32 f32)
            (loop $inf
              (br $inf)
            )
          )
        )
        "#,
    )
    .unwrap();

    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = Arc::new(WasmRuntime::new(&cfg).unwrap());
    let module = rt.compile_and_cache("hang", &infinite_wat).unwrap();
    let mut room = WasmRoom::instantiate(&rt, &module, "room_hang", 1, 2).unwrap();

    let rt_watchdog = rt.clone();
    let watchdog = std::thread::spawn(move || {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(5));
            rt_watchdog.tick_epoch();
        }
    });

    let err = room.call_on_tick(1, 0.016).expect_err("infinite loop must trap");
    assert!(matches!(err, WasmError::Wasmtime(_)));
    watchdog.join().unwrap();
}

#[test]
fn wasm_precompiled_cwasm_serialize_and_reload() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    rt.compile_and_cache("game_v1", &guest_wat()).unwrap();

    let cwasm = rt.serialize_module("game_v1").unwrap().expect("cached module");
    assert!(!cwasm.is_empty());

    let rt2 = WasmRuntime::new(&cfg).unwrap();
    let reloaded = unsafe { rt2.load_precompiled("game_v1", &cwasm) }.unwrap();
    let mut room = WasmRoom::instantiate(&rt2, &reloaded, "fast_boot", 7, 4).unwrap();
    room.call_on_create().unwrap();
    assert_eq!(room.logs(), &["hello-wasm"]);
}

#[test]
fn wasm_engine_bridges_spatial_physics_and_nav() {
    let bridge_wat = wat::parse_str(
        r#"
        (module
          (import "env" "host_spatial_upsert" (func $sp_upsert (param i32 f32 f32)))
          (import "env" "host_spatial_query" (func $sp_query (param f32 f32 f32 i32 i32) (result i32)))
          (import "env" "host_physics_spawn_ball" (func $ph_spawn (param i32 i32 f32 f32 f32)))
          (import "env" "host_physics_step" (func $ph_step))
          (import "env" "host_physics_raycast" (func $ph_ray (param f32 f32 f32 f32 f32) (result i32)))
          (import "env" "host_nav_find_path" (func $nav_path (param i32 i32 i32 i32 i32 i32) (result i32)))
          (import "env" "host_send_delta" (func $send_delta (param i32 i32)))

          (memory (export "memory") 1)

          (func (export "on_tick") (param $tick i32) (param $dt f32)
            ;; 1. Spatial upsert & query -> store count at addr 0
            (call $sp_upsert (i32.const 42) (f32.const 5.0) (f32.const 5.0))
            (i32.store (i32.const 0)
              (call $sp_query (f32.const 0.0) (f32.const 0.0) (f32.const 10.0) (i32.const 256) (i32.const 8))
            )

            ;; 2. Physics spawn + step + raycast -> store hit entity id at addr 4
            (call $ph_spawn (i32.const 99) (i32.const 1) (f32.const 10.0) (f32.const 0.0) (f32.const 1.0))
            (call $ph_step)
            (i32.store (i32.const 4)
              (call $ph_ray (f32.const 0.0) (f32.const 0.0) (f32.const 1.0) (f32.const 0.0) (f32.const 20.0))
            )

            ;; 3. Nav find_path -> store path len at addr 8
            (i32.store (i32.const 8)
              (call $nav_path (i32.const 0) (i32.const 0) (i32.const 2) (i32.const 0) (i32.const 512) (i32.const 16))
            )

            ;; Emit 12-byte result (3 x i32)
            (call $send_delta (i32.const 0) (i32.const 12))
          )
        )
        "#,
    )
    .unwrap();

    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    let module = rt.compile_and_cache("bridges", &bridge_wat).unwrap();
    let mut room = WasmRoom::instantiate(&rt, &module, "bridge_room", 1, 4).unwrap();

    room.host_mut().nav_grid2d = Some(engine_nav::NavGrid2D::new(
        3,
        2,
        vec![0, 1, 0, 0, 0, 0],
    ));

    room.call_on_tick(1, 0.016).unwrap();
    let deltas = room.take_deltas();
    assert_eq!(deltas.len(), 1);
    let out = &deltas[0];
    let spatial_count = i32::from_le_bytes(out[0..4].try_into().unwrap());
    let raycast_hit = i32::from_le_bytes(out[4..8].try_into().unwrap());
    let nav_len = i32::from_le_bytes(out[8..12].try_into().unwrap());

    assert_eq!(spatial_count, 1);
    assert_eq!(raycast_hit, 99);
    assert!(nav_len >= 3);
}
