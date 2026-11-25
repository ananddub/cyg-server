//! Core WASM runtime, host bridge, auto-diff, and `.cwasm` cache tests.

use engine_config::GameConfig;

use crate::{WasmRoom, WasmRuntime};

#[test]
fn core_wasm_lifecycle_input_and_outbound() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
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
    assert_eq!(outbound[1].data, [0x01, b'm', b'o', b'v', b'e']);

    assert_eq!(room.take_kicked(), vec![2]);
    assert_eq!(room.take_winner(), Some(1));

    let _ = module;
}

#[test]
fn core_wasm_entity_autodiff_and_spatial_query() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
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
