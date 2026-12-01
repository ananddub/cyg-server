//! Core WASM runtime, host bridge, auto-diff, and `.cwasm` cache tests.

use engine_config::GameConfig;

use crate::{WasmRoom, WasmRuntime};

// ─── ADVERSARIAL: snapshot must capture guest linear memory, not just room id ─
#[test]
fn bug17_snapshot_captures_guest_memory_not_only_room_id() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (memory (export "memory") 1)
            (func (export "on_create")
                (i32.store (i32.const 0) (i32.const 0xDEADBEEF))
                (i32.store (i32.const 4096) (i32.const 0xCAFEBABE))
            )
        )
    "#;
    let _module = rt.compile_and_cache("snap_v1", wat.as_bytes()).expect("compile");
    let pre = rt.get_pre_instance("snap_v1").expect("pre");
    let mut room = WasmRoom::instantiate_pre(&rt, &pre, "room-1", 42, 4).expect("spawn");
    room.call_on_create().expect("on_create");

    let snap = room.snapshot_memory();
    let raw = lz4_flex::decompress_size_prepended(&snap).expect("decompress");
    assert!(
        raw.len() >= 4096,
        "BUG-17: snapshot omitted guest memory (only {} bytes, expected full linear memory)",
        raw.len()
    );
}

#[test]
fn wasm_guest_collect_garbage_and_tick_gc() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (memory (export "memory") 1)
            (global $gc_runs (mut i32) (i32.const 0))
            (func (export "__collect")
                (global.set $gc_runs (i32.add (global.get $gc_runs) (i32.const 1)))
            )
            (func (export "on_tick") (param i32 f32)
                ;; noop
            )
        )
    "#;
    let _module = rt.compile_and_cache("gc_test", wat.as_bytes()).expect("compile");
    let pre = rt.get_pre_instance("gc_test").expect("pre");
    let mut room = WasmRoom::instantiate_pre(&rt, &pre, "room-gc", 1, 4).expect("spawn");

    // Explicit collect_garbage call
    room.collect_garbage().expect("collect_garbage");

    // Tick 10 triggers periodic GC
    room.call_on_tick(10, 0.05).expect("on_tick");

    // Dispose also triggers GC
    room.call_on_dispose().expect("on_dispose");
}

#[test]
fn core_wasm_lifecycle_input_and_outbound() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.rewind = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (import "env" "host_emit_msg" (func $emit (param i32 i32 i32 i32)))
            (import "env" "host_sync_state" (func $sync (param i32 i32 i32)))
            (import "env" "host_kick_player" (func $kick (param i32)))
            (import "env" "host_finish_match" (func $win (param i32)))
            (memory (export "memory") 1)
            (global $bump (mut i32) (i32.const 1024))
            (data (i32.const 0) "chat")
            (data (i32.const 16) "hi")
            (func (export "alloc") (param $len i32) (result i32)
                (local $ptr i32)
                (local.set $ptr (global.get $bump))
                (global.set $bump (i32.add (global.get $bump) (local.get $len)))
                (local.get $ptr)
            )
            (func (export "on_create")
                (call $emit (i32.const 0) (i32.const 4) (i32.const 16) (i32.const 2))
            )
            (func (export "on_input") (param $pid i32) (param $ptr i32) (param $len i32)
                (call $sync (i32.const 0) (local.get $ptr) (local.get $len))
            )
            (func (export "on_tick") (param $tick i32) (param $dt f32)
                (if (i32.eq (local.get $tick) (i32.const 5))
                    (then
                        (call $kick (i32.const 2))
                        (call $win (i32.const 1))
                    )
                )
            )
        )
    "#;

    let module = rt.compile_and_cache("game_v1", wat.as_bytes()).expect("compile");
    assert!(rt.get_module("game_v1").is_some());
    let pre = rt.get_pre_instance("game_v1").expect("pre");

    let mut room = WasmRoom::instantiate_pre(&rt, &pre, "room-1", 42, 4).expect("spawn");
    room.call_on_create().expect("on_create");
    room.call_on_input(7, b"move").expect("on_input");
    room.call_on_tick(5, 1.0 / 60.0).expect("on_tick");

    let outbound = room.take_outbound();
    assert_eq!(outbound.len(), 2);
    assert!(outbound[0].reliable);
    assert_eq!(outbound[0].data, [0x02, 4, 0, b'c', b'h', b'a', b't', b'h', b'i']);
    assert!(!outbound[1].reliable);
    // A guest `TAG_STATE` frame is closed with `OP_TIME` (tick 0, ms 0 here).
    assert_eq!(
        outbound[1].data,
        [0x01, b'm', b'o', b'v', b'e', 0x0B, 0, 0, 0, 0, 0, 0, 0, 0]
    );

    assert_eq!(room.take_kicked(), vec![2]);
    assert_eq!(room.take_winner(), Some(1));

    let _ = module;
}

#[test]
fn core_wasm_entity_autodiff_and_spatial_query() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.rewind = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (import "env" "host_entity_set_i32" (func $set_i32 (param i32 i32 i32 i32)))
            (import "env" "host_entity_set_f32" (func $set_f32 (param i32 i32 i32 f32)))
            (import "env" "host_entity_flush" (func $flush))
            (import "env" "host_spatial_upsert" (func $sp_up (param i32 f32 f32)))
            (import "env" "host_spatial_query" (func $sp_q (param f32 f32 f32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "on_tick") (param $tick i32) (param $dt f32)
                (call $set_i32 (i32.const 10) (i32.const 1) (i32.const 1) (i32.const 100))
                (call $set_f32 (i32.const 10) (i32.const 2) (i32.const 0) (f32.const 5.5))
                (call $flush)
                (call $sp_up (i32.const 10) (f32.const 1.0) (f32.const 2.0))
                (drop (call $sp_q (f32.const 1.0) (f32.const 2.0) (f32.const 5.0) (i32.const 64) (i32.const 8)))
            )
        )
    "#;

    let module = rt.compile_and_cache("autodiff", wat.as_bytes()).expect("compile");
    let mut room = WasmRoom::instantiate(&rt, &module, "r-auto", 7, 4).expect("spawn");

    // First tick: both reliable i32 and unreliable f32 emit deltas.
    room.call_on_tick(1, 0.016).expect("tick 1");
    let first = room.take_outbound();
    assert_eq!(first.len(), 2);
    assert!(first[0].reliable);
    assert!(!first[1].reliable);

    // Second tick with unchanged values: zero deltas emitted!
    room.call_on_tick(2, 0.016).expect("tick 2");
    assert!(room.take_outbound().is_empty());
}

#[test]
fn core_wasm_cwasm_serialize_and_reload() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.rewind = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"(module (memory (export "memory") 1) (func (export "on_create")))"#;
    rt.compile_and_cache("cached", wat.as_bytes()).expect("compile");
    let cwasm = rt
        .serialize_module("cached")
        .expect("serialize")
        .expect("some bytes");

    let rt2 = WasmRuntime::new(&cfg).expect("runtime 2");
    let module = unsafe { rt2.load_precompiled("cached", &cwasm) }.expect("deserialize");
    let mut room = WasmRoom::instantiate(&rt2, &module, "r-cwasm", 1, 4).expect("spawn");
    room.call_on_create().expect("on_create");
}

#[test]
fn core_wasm_epoch_watchdog_interrupts_infinite_loop() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.rewind = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (memory (export "memory") 1)
            (func (export "on_tick") (param i32 f32)
                (loop $l (br $l))
            )
        )
    "#;
    let module = rt.compile_and_cache("loop", wat.as_bytes()).expect("compile");
    let mut room = WasmRoom::instantiate(&rt, &module, "r-loop", 1, 1).expect("spawn");

    let engine = rt.engine.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(15));
        engine.increment_epoch();
    });

    let err = room.call_on_tick(1, 0.016).unwrap_err();
    match err {
        crate::WasmError::Wasmtime(e) => {
            assert_eq!(
                e.downcast_ref::<wasmtime::Trap>(),
                Some(&wasmtime::Trap::Interrupt),
                "unexpected error: {e:?}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn core_wasm_runs_colyseus_style_assemblyscript_room() {
    let sdk_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/server/assemblyscript");
    let out_wasm = std::env::temp_dir().join("cyg_as_example_test.wasm");
    let status = match std::process::Command::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sdk/server/assemblyscript/node_modules/.bin/asc"),
    )
        .current_dir(&sdk_dir)
        .args([
            "example.ts",
            "--outFile",
            out_wasm.to_str().unwrap(),
            "--runtime",
            "incremental",
            "--optimize",
            "--transform",
            "./transform.mjs",
        ])
        .status()
    {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => panic!("failed to invoke asc: {e}"),
    };
    assert!(status.success(), "asc compile failed");

    let wasm_bytes = std::fs::read(&out_wasm).expect("read compiled wasm");
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.spatial_2d = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let module = rt.compile_and_cache("as_arena", &wasm_bytes).expect("compile");
    let mut room = WasmRoom::instantiate(&rt, &module, "r-as", 11, 8).expect("spawn");

    room.call_on_create().expect("on_create");
    room.call_on_join(1).expect("on_join");
    let join_out = room.take_outbound();
    assert_eq!(join_out.len(), 1);
    assert!(join_out[0].reliable);
    assert_eq!(
        join_out[0].data,
        [0x02, 4, 0, b'c', b'h', b'a', b't', b'1', b' ', b'j', b'o', b'i', b'n', b'e', b'd', b'.']
    );

    // Tick 1: flushes initial reliable hp (100) and unreliable x,y (0,0) as 2 batches
    room.call_on_tick(1, 0.016).expect("tick 1");
    let tick1_out = room.take_outbound();
    assert_eq!(tick1_out.len(), 2);
    assert!(tick1_out.iter().any(|d| d.reliable));
    assert!(tick1_out.iter().any(|d| !d.reliable));

    // Send typed "move" message: [0x02][4,0]["move"][f32(12.5)][f32(24.0)]
    let mut msg = vec![0x02, 4, 0, b'm', b'o', b'v', b'e'];
    msg.extend_from_slice(&12.5f32.to_le_bytes());
    msg.extend_from_slice(&24.0f32.to_le_bytes());
    room.call_on_input(1, &msg).expect("on_input move");

    // Tick 2: only unreliable x,y changed -> only 1 unreliable delta emitted
    room.call_on_tick(2, 0.016).expect("tick 2");
    let tick2_out = room.take_outbound();
    assert_eq!(tick2_out.len(), 1);
    assert!(!tick2_out[0].reliable);
    assert_eq!(
        room.host()
            .spatial2d
            .as_ref()
            .unwrap()
            .query_radius([12.5, 24.0], 1.0)
            .len(),
        1
    );

    room.call_on_leave(1, true).expect("on_leave");
    let leave_out = room.take_outbound();
    assert!(leave_out.iter().any(|d| {
        d.data == [0x02, 4, 0, b'c', b'h', b'a', b't', b'1', b' ', b'l', b'e', b'f', b't', b'.']
    }));
}

#[test]
fn core_wasm_rewind_clock_and_rtt() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.features.rewind = true;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (import "env" "host_clock_ticks" (func $ticks (result i32)))
            (import "env" "host_clock_ms" (func $ms (result f64)))
            (import "env" "host_client_rtt" (func $rtt (param i32) (result f32)))
            (import "env" "host_client_jitter" (func $jitter (param i32) (result f32)))
            (import "env" "host_rewind_record" (func $rec (param i32 f32 f32 f32)))
            (import "env" "host_rewind_at_rtt" (func $rew_rtt (param i32 i32 f32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "on_tick") (param $tick i32) (param $dt f32)
                (call $rec (i32.const 10) (f32.convert_i32_s (call $ticks)) (f32.const 0.0) (f32.const 0.0))
                (if (i32.eq (local.get $tick) (i32.const 10))
                    (then
                        (drop (call $ms))
                        (drop (call $rtt (i32.const 1)))
                        (drop (call $jitter (i32.const 1)))
                        (drop (call $rew_rtt (i32.const 10) (i32.const 1) (f32.const 100.0) (i32.const 0)))
                    )
                )
            )
        )
    "#;

    let module = rt.compile_and_cache("rewind_test", wat.as_bytes()).expect("compile");
    let mut room = WasmRoom::instantiate(&rt, &module, "r-rew", 1, 4).expect("spawn");
    room.set_peer_rtt(1, 50.0, 5.0);

    for t in 1..=10 {
        room.call_on_tick(t, 0.01).expect("tick");
    }

    // At tick 10 with 50ms RTT @ 100Hz = 5 ticks back => target_tick = 5.0 => x = 5.0!
    let mem = room.host();
    assert_eq!(mem.tick, 10);
    assert!((mem.clock_ms - 100.0).abs() < 0.01);
    let snap = mem
        .rewind
        .as_ref()
        .unwrap()
        .sample(engine_core::EntityId(10), 5.0)
        .expect("rewind sample");
    assert!((snap.pos.x - 5.0).abs() < 0.001);
}

#[test]
fn optional_subsystems_are_none_by_default() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let wat = r#"(module (memory (export "memory") 1) (func (export "on_create")))"#;
    let module = rt.compile_and_cache("minimal", wat.as_bytes()).expect("compile");
    let room = WasmRoom::instantiate(&rt, &module, "r-min", 1, 4).expect("spawn");
    let h = room.host();
    assert!(h.spatial2d.is_none());
    assert!(h.spatial3d.is_none());
    assert!(h.physics2d.is_none());
    assert!(h.physics3d.is_none());
    assert!(h.rewind.is_none());
    assert!(h.nav_grid2d.is_none());
}

#[test]
fn core_wasm_nav_grid_respects_feature_flag() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");

    let wat = r#"
        (module
            (import "env" "host_nav_init_grid" (func $init (param i32 i32) (result i32)))
            (import "env" "host_nav_set_blocked" (func $block (param i32 i32 i32)))
            (import "env" "host_nav_find_path" (func $find (param i32 i32 i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (global $ok (mut i32) (i32.const 0))
            (global $pts (mut i32) (i32.const 0))
            (func (export "on_create")
                (global.set $ok (call $init (i32.const 8) (i32.const 8)))
                (call $block (i32.const 1) (i32.const 0) (i32.const 1))
                (global.set $pts (call $find (i32.const 0) (i32.const 0) (i32.const 3) (i32.const 0) (i32.const 0) (i32.const 32)))
            )
            (func (export "on_tick") (param i32 f32)
                (i32.store (i32.const 512) (global.get $ok))
                (i32.store (i32.const 516) (global.get $pts))
            )
        )
    "#;

    let module = rt.compile_and_cache("nav_test", wat.as_bytes()).expect("compile");

    // Disabled by default: init returns 0, nav_grid2d stays None, find returns 0.
    let mut room_off = WasmRoom::instantiate(&rt, &module, "r-nav-off", 1, 4).expect("spawn off");
    room_off.call_on_create().expect("on_create off");
    room_off.call_on_tick(1, 0.016).expect("tick off");
    assert!(room_off.host().nav_grid2d.is_none());

    // Enabled via FeaturesConfig: init returns 1, blocks tile (1, 0), finds path.
    let mut cfg_on = GameConfig::default();
    cfg_on.wasm_pooling = false;
    cfg_on.features.nav_2d = true;
    let rt_on = WasmRuntime::new(&cfg_on).expect("runtime on");
    let module_on = rt_on.compile_and_cache("nav_test_on", wat.as_bytes()).expect("compile on");
    let mut room_on = WasmRoom::instantiate(&rt_on, &module_on, "r-nav-on", 1, 4).expect("spawn on");
    room_on.call_on_create().expect("on_create on");
    room_on.call_on_tick(1, 0.016).expect("tick on");
    let grid = room_on.host().nav_grid2d.as_ref().expect("nav_grid2d allocated");
    assert_eq!(grid.width, 8);
    assert_eq!(grid.height, 8);
    assert!(!grid.is_walkable(1, 0));
    assert!(grid.is_walkable(0, 0));
    let path = grid.find_path_8dir((0, 0), (3, 0)).expect("path around block");
    assert!(!path.contains(&(1, 0)));
    assert_eq!(path.last().copied(), Some((3, 0)));
}

#[test]
fn core_wasm_runs_as_define_room_and_plugins() {
    let sdk_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../sdk/server/assemblyscript")
        .canonicalize()
        .expect("canonical sdk_dir");
    let ts_path = std::env::temp_dir().join("cyg_multi_room_plugin_test.ts");
    let out_wasm = std::env::temp_dir().join("cyg_multi_room_plugin_test.wasm");

    let ts_src = r#"
import { Client, defineRoom, Reader, RelayRoom, Room, RoomPlugin } from "cyg";
export { alloc, on_create, on_dispose, on_drop, on_input, on_join, on_leave, on_reconnect, on_tick } from "cyg";

class AntiSpamPlugin extends RoomPlugin {
  onMessage(_room: Room, _client: Client, type: string, _msg: Reader): bool {
    return type == "spam";
  }
}

class ArenaRoom extends Room {
  onCreate(): void {
    this.use(new AntiSpamPlugin());
    this.onMessage("ping", (_client: Client, _msg: Reader, room: Room): void => {
      room.broadcast("pong", "ok");
    });
  }
}

defineRoom("arena", (): Room => new ArenaRoom());
defineRoom("relay", (): Room => new RelayRoom());
"#;
    std::fs::write(&ts_path, ts_src).expect("write temp ts");

    let status = match std::process::Command::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../sdk/server/assemblyscript/node_modules/.bin/asc"),
    )
        .args([
            ts_path.to_str().unwrap(),
            "--lib",
            sdk_dir.to_str().unwrap(),
            "--outFile",
            out_wasm.to_str().unwrap(),
            "--runtime",
            "incremental",
            "--optimize",
        ])
        .status()
    {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = std::fs::remove_file(&ts_path);
            return;
        }
        Err(e) => panic!("failed to invoke asc: {e}"),
    };
    assert!(status.success(), "asc compile failed");

    let wasm_bytes = std::fs::read(&out_wasm).expect("read compiled wasm");
    let _ = std::fs::remove_file(&ts_path);
    let _ = std::fs::remove_file(&out_wasm);

    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let module = rt.compile_and_cache("as_multi_room", &wasm_bytes).expect("compile");

    // 2) "relay_1" from the SAME WASM module resolves to built-in RelayRoom
    let mut relay = WasmRoom::instantiate(&rt, &module, "relay_1", 2, 8).expect("spawn relay");
    relay.call_on_create().expect("relay on_create");
    relay.call_on_join(7).expect("relay on_join");
    let relay_out = relay.take_outbound();
    assert_eq!(relay_out.len(), 1, "relay_out was empty");
    assert_eq!(
        relay_out[0].data,
        [0x02, 13, 0, b'p', b'l', b'a', b'y', b'e', b'r', b'_', b'j', b'o', b'i', b'n', b'e', b'd', b'7']
    );

    // 1) "arena_1" resolves to ArenaRoom + AntiSpamPlugin
    let mut arena = WasmRoom::instantiate(&rt, &module, "arena_1", 1, 8).expect("spawn arena");
    arena.call_on_create().expect("arena on_create");
    arena.call_on_join(1).expect("arena on_join");
    let _ = arena.take_outbound();

    // "spam" is consumed by AntiSpamPlugin -> no outbound
    let spam_msg = [0x02, 4, 0, b's', b'p', b'a', b'm'];
    arena.call_on_input(1, &spam_msg).expect("spam input");
    assert!(arena.take_outbound().is_empty());

    // "ping" passes plugin and triggers ArenaRoom handler -> broadcasts "pong" "ok"
    let ping_msg = [0x02, 4, 0, b'p', b'i', b'n', b'g'];
    arena.call_on_input(1, &ping_msg).expect("ping input");
    let arena_out = arena.take_outbound();
    assert_eq!(arena_out.len(), 1, "arena_out was empty");
    assert_eq!(
        arena_out[0].data,
        [0x02, 4, 0, b'p', b'o', b'n', b'g', b'o', b'k']
    );
}

mod shuttle_tests {
    use super::*;
    use std::sync::Arc;

    fn minimal_room_wasm() -> Vec<u8> {
        wat::parse_str(
            r#"
            (module
              (memory (export "memory") 1)
              (func (export "on_create"))
              (func (export "on_join") (param i32))
              (func (export "on_tick") (param i32 f32))
            )
            "#,
        )
        .unwrap()
    }

    fn test_runtime() -> Arc<WasmRuntime> {
        let mut cfg = GameConfig::default();
        cfg.wasm_pooling = false;
        Arc::new(WasmRuntime::new(&cfg).unwrap())
    }

    fn run_shuttle<F>(f: F)
    where
        F: Fn() + Send + Sync + 'static,
    {
        let mut cfg = shuttle::Config::new();
        cfg.stack_size = 2 * 1024 * 1024;
        let scheduler = shuttle::scheduler::RandomScheduler::new(10);
        shuttle::Runner::new(scheduler, cfg).run(f);
    }

    #[test]
    fn shuttle_wasm_concurrent_compile_and_get_module() {
        let wasm = Arc::new(minimal_room_wasm());
        run_shuttle(move || {
                let rt = test_runtime();
                let mut handles = Vec::new();

                for _ in 0..2 {
                    let r = Arc::clone(&rt);
                    let w = Arc::clone(&wasm);
                    handles.push(shuttle::thread::spawn(move || {
                        r.compile_and_cache("arena", &w).unwrap();
                    }));
                }

                for _ in 0..3 {
                    let r = Arc::clone(&rt);
                    handles.push(shuttle::thread::spawn(move || {
                        let _ = r.get_module("arena");
                        shuttle::thread::yield_now();
                        let _ = r.get_pre_instance("arena");
                    }));
                }

                for h in handles {
                    h.join().unwrap();
                }
                assert!(rt.get_module("arena").is_some());
                assert!(rt.get_pre_instance("arena").is_some());
        });
    }

    #[test]
    fn shuttle_wasm_concurrent_serialize_and_recompile() {
        let wasm = Arc::new(minimal_room_wasm());
        run_shuttle(move || {
                let rt = test_runtime();
                rt.compile_and_cache("arena", &wasm).unwrap();

                let r1 = Arc::clone(&rt);
                let w1 = Arc::clone(&wasm);
                let writer = shuttle::thread::spawn(move || {
                    r1.compile_and_cache("arena", &w1).unwrap();
                });

                let r2 = Arc::clone(&rt);
                let reader = shuttle::thread::spawn(move || {
                    let bytes = r2.serialize_module("arena").unwrap();
                    assert!(bytes.is_some());
                    assert!(!bytes.unwrap().is_empty());
                });

                writer.join().unwrap();
                reader.join().unwrap();
        });
    }

    #[test]
    fn shuttle_wasm_epoch_watchdog_concurrent_with_room_ticks() {
        let wasm = Arc::new(minimal_room_wasm());
        run_shuttle(move || {
                let rt = test_runtime();
                let module = rt.compile_and_cache("arena", &wasm).unwrap();

                let r_wd = Arc::clone(&rt);
                let watchdog = shuttle::thread::spawn(move || {
                    for _ in 0..4 {
                        r_wd.tick_epoch();
                        shuttle::thread::yield_now();
                    }
                });

                let r_sim = Arc::clone(&rt);
                let m_sim = module.clone();
                let sim = shuttle::thread::spawn(move || {
                    let mut room =
                        WasmRoom::instantiate(&r_sim, &m_sim, "arena", 1, 8).unwrap();
                    room.call_on_create().unwrap();
                    room.call_on_tick(1, 0.016).unwrap();
                });

                watchdog.join().unwrap();
                sim.join().unwrap();
        });
    }

    #[test]
    fn shuttle_wasm_concurrent_room_instantiation_isolated() {
        let wasm = Arc::new(minimal_room_wasm());
        run_shuttle(move || {
                let rt = test_runtime();
                let module = rt.compile_and_cache("arena", &wasm).unwrap();

                let mut handles = Vec::new();
                for i in 0..3 {
                    let r = Arc::clone(&rt);
                    let m = module.clone();
                    handles.push(shuttle::thread::spawn(move || {
                        let mut room =
                            WasmRoom::instantiate(&r, &m, &format!("room_{i}"), i as u64 + 1, 8)
                                .unwrap();
                        room.call_on_create().unwrap();
                        room.call_on_join(1).unwrap();
                    }));
                }

                for h in handles {
                    h.join().unwrap();
                }
        });
    }

    #[test]
    fn shuttle_wasm_concurrent_hot_reload_multiple_keys() {
        let wasm = Arc::new(minimal_room_wasm());
        run_shuttle(move || {
                let rt = test_runtime();
                let mut handles = Vec::new();

                for i in 0..4 {
                    let r = Arc::clone(&rt);
                    let w = Arc::clone(&wasm);
                    handles.push(shuttle::thread::spawn(move || {
                        let key = format!("mod_{}", i % 2);
                        r.compile_and_cache(&key, &w).unwrap();
                        shuttle::thread::yield_now();
                        assert!(r.get_module(&key).is_some());
                    }));
                }

                for h in handles {
                    h.join().unwrap();
                }
        });
    }

    fn broadcasting_room_wasm() -> Vec<u8> {
        wat::parse_str(
            r#"
            (module
              (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
              (memory (export "memory") 1)
              (data (i32.const 0) "\de\ad\be\ef")
              (func (export "alloc") (param i32) (result i32) (i32.const 64))
              (func (export "on_create"))
              (func (export "on_join") (param i32))
              (func (export "on_input") (param i32 i32 i32)
                (call $bcast (i32.const 0) (i32.const 0) (i32.const 4))
              )
              (func (export "on_tick") (param i32 f32)
                (call $bcast (i32.const 0) (i32.const 0) (i32.const 4))
              )
              (func (export "on_leave") (param i32))
            )
            "#,
        )
        .unwrap()
    }

    #[test]
    fn shuttle_wasm_host_broadcast_and_take_outbound_isolated_across_rooms() {
        let wasm = Arc::new(broadcasting_room_wasm());
        run_shuttle(move || {
            let rt = test_runtime();
            let module = rt.compile_and_cache("bcast", &wasm).unwrap();

            let mut handles = Vec::new();
            for i in 0..3 {
                let r = Arc::clone(&rt);
                let m = module.clone();
                handles.push(shuttle::thread::spawn(move || {
                    let mut room =
                        WasmRoom::instantiate(&r, &m, &format!("bcast_{i}"), i as u64 + 1, 8)
                            .unwrap();
                    room.call_on_create().unwrap();
                    room.call_on_join(1).unwrap();
                    room.call_on_tick(1, 0.016).unwrap();
                    let out = room.take_outbound();
                    assert_eq!(out.len(), 1);
                    assert_eq!(&out[0].data[..], &[0xde, 0xad, 0xbe, 0xef]);
                    assert!(room.take_outbound().is_empty());
                }));
            }

            for h in handles {
                h.join().unwrap();
            }
        });
    }

    #[test]
    fn shuttle_wasm_full_lifecycle_input_tick_leave_with_watchdog() {
        let wasm = Arc::new(broadcasting_room_wasm());
        run_shuttle(move || {
            let rt = test_runtime();
            let module = rt.compile_and_cache("life", &wasm).unwrap();

            let r_wd = Arc::clone(&rt);
            let watchdog = shuttle::thread::spawn(move || {
                for _ in 0..4 {
                    r_wd.tick_epoch();
                    shuttle::thread::yield_now();
                }
            });

            let r_sim = Arc::clone(&rt);
            let m_sim = module.clone();
            let sim = shuttle::thread::spawn(move || {
                let mut room = WasmRoom::instantiate(&r_sim, &m_sim, "life_1", 42, 8).unwrap();
                room.call_on_create().unwrap();
                room.call_on_join(7).unwrap();
                room.call_on_input(7, &[1, 2, 3, 4]).unwrap();
                room.call_on_tick(1, 0.016).unwrap();
                let out = room.take_outbound();
                assert_eq!(out.len(), 2);
                room.call_on_leave(7, true).unwrap();
            });

            watchdog.join().unwrap();
            sim.join().unwrap();
        });
    }
}

const STAMP_WAT: &str = r#"
    (module
        (import "env" "host_sync_state" (func $sync (param i32 i32 i32)))
        (import "env" "host_send_to" (func $send_to (param i32 i32 i32 i32)))
        (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
        (import "env" "host_set_state_stamp" (func $stamp (param i32)))
        (memory (export "memory") 1)
        (global $bump (mut i32) (i32.const 1024))
        ;; 0: TAG_STATE + "ab"   16: SYNC_END-like tag (0x04) + "z"
        (data (i32.const 0) "\01ab")
        (data (i32.const 16) "\04z")
        (func (export "alloc") (param $len i32) (result i32)
            (local $ptr i32)
            (local.set $ptr (global.get $bump))
            (global.set $bump (i32.add (global.get $bump) (local.get $len)))
            (local.get $ptr))
        (func (export "on_input") (param $pid i32) (param $ptr i32) (param $len i32)
            (call $stamp (i32.load8_u (local.get $ptr)))
            (call $sync (i32.const 0) (i32.const 1) (i32.const 2))
            (call $send_to (i32.const 3) (i32.const 1) (i32.const 0) (i32.const 3))
            (call $bcast (i32.const 0) (i32.const 0) (i32.const 3))
            (call $bcast (i32.const 1) (i32.const 16) (i32.const 2)))
    )
"#;

fn stamp_room() -> (WasmRuntime, WasmRoom) {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    rt.compile_and_cache("stamp", STAMP_WAT.as_bytes()).expect("compile");
    let pre = rt.get_pre_instance("stamp").expect("pre");
    let room = WasmRoom::instantiate_pre(&rt, &pre, "r", 1, 4).expect("spawn");
    (rt, room)
}

/// `[OP_TIME=0x0B][tick i32][server_ms u32]`
fn stamp_bytes(tick: i32, ms: u32) -> Vec<u8> {
    let mut v = vec![0x0B];
    v.extend_from_slice(&tick.to_le_bytes());
    v.extend_from_slice(&ms.to_le_bytes());
    v
}

#[test]
fn guest_state_frames_are_stamped_with_server_time() {
    let (_rt, mut room) = stamp_room();
    room.set_server_time(42, 123_456);
    room.call_on_input(1, &[1]).expect("on_input");
    let out = room.take_outbound();
    assert_eq!(out.len(), 4);
    let stamp = stamp_bytes(42, 123_456);
    // host_sync_state, host_send_to and host_broadcast TAG_STATE frames: stamped once.
    for (i, body) in [(0, &b"\x01ab"[..]), (1, b"\x01ab"), (2, b"\x01ab")] {
        let expect = [body, &stamp[..]].concat();
        // sync_state frame carries only the 2 payload bytes after the tag.
        assert_eq!(out[i].data, expect, "frame {i}");
    }
    // A frame that is not TAG_STATE is forwarded untouched.
    assert_eq!(out[3].data, [0x04, b'z']);
    assert_eq!(out[1].target_player, Some(3));
    assert_eq!(out[0].target_player, None);
}

#[test]
fn state_stamp_opt_out_and_back_in() {
    let (_rt, mut room) = stamp_room();
    room.set_server_time(7, 70);
    room.call_on_input(1, &[0]).expect("off");
    for d in room.take_outbound() {
        assert!(!d.data.contains(&0x0B), "no stamp when disabled: {:?}", d.data);
    }
    room.call_on_input(1, &[1]).expect("on");
    let out = room.take_outbound();
    assert!(out[0].data.ends_with(&stamp_bytes(7, 70)));
}

#[test]
fn stamp_wraps_server_ms_to_32_bits_and_follows_set_server_time() {
    let (_rt, mut room) = stamp_room();
    room.set_server_time(1, (1u64 << 32) + 5);
    room.call_on_input(1, &[1]).expect("a");
    assert!(room.take_outbound()[0].data.ends_with(&stamp_bytes(1, 5)));
    room.set_server_time(2, 9);
    room.call_on_input(1, &[1]).expect("b");
    assert!(room.take_outbound()[0].data.ends_with(&stamp_bytes(2, 9)));
}

#[test]
fn room_clock_is_the_server_clock_once_stamped() {
    let (_rt, mut room) = stamp_room();
    // before any server stamp the clock just counts the ticks' dt
    room.call_on_tick(1, 0.5).expect("tick");
    assert!((room.host().clock_ms - 500.0).abs() < 0.01);
    // a room created long after the server started: its clock is the server's (full width), not 0-based,
    // so a guest's stamps (trains, timers) agree with the `serverTime` clients estimate
    room.set_server_time(2, (1u64 << 32) + 7_000);
    assert_eq!(room.host().clock_ms, ((1u64 << 32) + 7_000) as f64);
    // ticks no longer add dt on top of the stamped clock
    room.call_on_tick(2, 0.5).expect("tick");
    assert_eq!(room.host().clock_ms, ((1u64 << 32) + 7_000) as f64);
    room.set_server_time(3, (1u64 << 32) + 7_033);
    assert_eq!(room.host().clock_ms, ((1u64 << 32) + 7_033) as f64);
}

// ─── The guest SDK's declared imports and the host's linker agree ────────────
fn val_ty(t: engine_sdk::abi::WasmTy) -> wasmtime::ValType {
    use engine_sdk::abi::WasmTy;
    match t {
        WasmTy::I32 => wasmtime::ValType::I32,
        WasmTy::F32 => wasmtime::ValType::F32,
        WasmTy::F64 => wasmtime::ValType::F64,
    }
}

#[test]
fn every_sdk_host_import_is_registered_with_the_same_signature() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let mut store = wasmtime::Store::new(&rt.engine, crate::state::HostState::new("_imports", 0));

    let funcs: Vec<(String, wasmtime::Func)> = rt
        .linker
        .iter(&mut store)
        .filter(|(module, _, _)| *module == "env")
        .filter_map(|(_, name, ext)| match ext {
            wasmtime::Extern::Func(f) => Some((name.to_owned(), f)),
            _ => None,
        })
        .collect();
    let registered: std::collections::HashMap<String, wasmtime::FuncType> =
        funcs.into_iter().map(|(name, f)| (name, f.ty(&store))).collect();

    let mut declared = std::collections::HashSet::new();
    for import in engine_sdk::abi::HOST_IMPORTS {
        assert!(declared.insert(import.name), "`{}` is declared twice", import.name);
        let ty = registered
            .get(import.name)
            .unwrap_or_else(|| panic!("SDK import `{}` is not registered in the linker", import.name));
        let params: Vec<_> = ty.params().collect();
        let results: Vec<_> = ty.results().collect();
        let want_params: Vec<_> = import.params.iter().map(|t| val_ty(*t)).collect();
        let want_results: Vec<_> = import.result.map(val_ty).into_iter().collect();
        assert_eq!(
            params.len(),
            want_params.len(),
            "`{}`: parameter count differs from the host",
            import.name
        );
        for (got, want) in params.iter().zip(&want_params) {
            assert!(wasmtime::ValType::eq(got, want), "`{}`: parameter type differs", import.name);
        }
        assert_eq!(results.len(), want_results.len(), "`{}`: result arity differs", import.name);
        for (got, want) in results.iter().zip(&want_results) {
            assert!(wasmtime::ValType::eq(got, want), "`{}`: result type differs", import.name);
        }
    }
    assert!(declared.len() > 50, "the SDK declares its imports");
}
