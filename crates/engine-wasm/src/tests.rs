use super::*;
use engine_config::GameConfig;
use std::sync::Arc;
use std::time::Duration;

fn guest_component_wat() -> Vec<u8> {
    wat::parse_str(
        r#"
        (component
          (import "cyg:game/host@0.1.0" (instance $host
            (export "host-send-delta" (func (param "data" (list u8))))
            (export "host-random-u32" (func (result u32)))
          ))
          (core module $mem_mod
            (memory (export "memory") 1 4)
            (data (i32.const 16) "\01\02\03\04")
          )
          (core instance $mem_inst (instantiate $mem_mod))
          (core func $delta_lower (canon lower (func $host "host-send-delta") (memory (core memory $mem_inst "memory"))))
          (core func $rng_lower (canon lower (func $host "host-random-u32")))
          (core module $m
            (import "mem" "memory" (memory 1 4))
            (import "host" "host-send-delta" (func $host_send_delta (param i32 i32)))
            (import "host" "host-random-u32" (func $host_random_u32 (result i32)))

            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              (i32.const 1024)
            )
            (func (export "on-create"))
            (func (export "on-join") (param i32))
            (func (export "on-tick") (param i32 f32)
              (drop (call $host_random_u32))
              (call $host_send_delta (i32.const 16) (i32.const 4))
            )
            (func (export "on-input") (param i32 i32 i32)
              (call $host_send_delta (local.get 1) (local.get 2))
            )
            (func (export "on-leave") (param i32))
            (func (export "on-dispose"))
          )
          (core instance $mi (instantiate $m
            (with "mem" (instance $mem_inst))
            (with "host" (instance
              (export "host-send-delta" (func $delta_lower))
              (export "host-random-u32" (func $rng_lower))
            ))
          ))
          (func (export "on-create") (canon lift (core func $mi "on-create")))
          (func (export "on-join") (param "player-id" s32) (canon lift (core func $mi "on-join")))
          (func (export "on-tick") (param "tick" s32) (param "dt" f32) (canon lift (core func $mi "on-tick")))
          (func (export "on-input") (param "player-id" s32) (param "payload" (list u8))
            (canon lift (core func $mi "on-input") (memory (core memory $mem_inst "memory")) (realloc (core func $mi "cabi_realloc")))
          )
          (func (export "on-leave") (param "player-id" s32) (canon lift (core func $mi "on-leave")))
          (func (export "on-dispose") (canon lift (core func $mi "on-dispose")))
        )
        "#,
    )
    .expect("valid component WAT")
}

#[test]
fn wit_component_lifecycle_host_log_and_delta() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    let comp = rt.compile_and_cache("game_v1", &guest_component_wat()).unwrap();
    assert!(rt.get_component("game_v1").is_some());

    let mut room = WasmRoom::instantiate(&rt, &comp, "room_1", 42, 4).unwrap();
    room.call_on_create().unwrap();

    room.call_on_tick(10, 0.016).unwrap();
    room.call_on_input(1, &[9, 8, 7]).unwrap();
    let deltas = room.take_deltas();
    assert_eq!(deltas, vec![vec![1, 2, 3, 4], vec![9, 8, 7]]);
}

#[test]
fn wit_component_precompiled_cwasm_and_disk_cache() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt1 = WasmRuntime::new(&cfg).unwrap();

    let comp_bytes = guest_component_wat();
    let hash = blake3::hash(&comp_bytes).to_hex();
    let cache_base = std::env::temp_dir().join(format!(
        "cyg_wit_cache_{}.cwasm",
        std::process::id()
    ));
    let hashed_path = cache_base.with_extension(format!("{}.cwasm", &hash[..16]));
    let _ = std::fs::remove_file(&hashed_path);

    unsafe {
        rt1.compile_or_load_cached("cached_game", &comp_bytes, &cache_base)
            .unwrap();
    }
    assert!(hashed_path.exists());

    let rt2 = WasmRuntime::new(&cfg).unwrap();
    unsafe {
        rt2.compile_or_load_cached("cached_game", &comp_bytes, &cache_base)
            .unwrap();
    }
    let pre = rt2.get_pre_instance("cached_game").unwrap();
    let mut room = WasmRoom::instantiate_pre(&rt2, &pre, "pre_room", 99, 4).unwrap();
    room.call_on_create().unwrap();
    room.call_on_tick(1, 0.016).unwrap();
    assert_eq!(room.take_deltas(), vec![vec![1, 2, 3, 4]]);

    let _ = std::fs::remove_file(&hashed_path);
}

#[test]
fn wit_component_epoch_watchdog_traps_infinite_loop() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = Arc::new(WasmRuntime::new(&cfg).unwrap());
    let hang_wat = wat::parse_str(
        r#"
        (component
          (core module $mem_mod
            (memory (export "memory") 1)
          )
          (core instance $mem_inst (instantiate $mem_mod))
          (core module $m
            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              (i32.const 1024)
            )
            (func (export "on-create"))
            (func (export "on-join") (param i32))
            (func (export "on-tick") (param i32 f32)
              (loop $l (br $l))
            )
            (func (export "on-input") (param i32 i32 i32))
            (func (export "on-leave") (param i32))
            (func (export "on-dispose"))
          )
          (core instance $mi (instantiate $m))
          (func (export "on-create") (canon lift (core func $mi "on-create")))
          (func (export "on-join") (param "player-id" s32) (canon lift (core func $mi "on-join")))
          (func (export "on-tick") (param "tick" s32) (param "dt" f32) (canon lift (core func $mi "on-tick")))
          (func (export "on-input") (param "player-id" s32) (param "payload" (list u8))
            (canon lift (core func $mi "on-input") (memory (core memory $mem_inst "memory")) (realloc (core func $mi "cabi_realloc")))
          )
          (func (export "on-leave") (param "player-id" s32) (canon lift (core func $mi "on-leave")))
          (func (export "on-dispose") (canon lift (core func $mi "on-dispose")))
        )
        "#,
    )
    .unwrap();
    let comp = rt.compile_and_cache("hang", &hang_wat).unwrap();
    let mut room = WasmRoom::instantiate(&rt, &comp, "room_hang", 1, 2).unwrap();

    let rt_watchdog = rt.clone();
    std::thread::spawn(move || {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(5));
            rt_watchdog.tick_epoch();
        }
    });

    assert!(room.call_on_tick(1, 0.016).is_err());
}

#[test]
fn wit_component_host_trait_bridges_spatial_physics_and_nav() {
    use crate::wit_host::cyg::game::host::Host;

    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).unwrap();
    assert!(rt.get_component("missing").is_none());

    let mut host = HostState::new("wit_room", 7);
    host.nav_grid2d = Some(engine_nav::NavGrid2D::new(
        3,
        2,
        vec![0, 1, 0, 0, 0, 0],
    ));
    host.host_send_delta(vec![1, 2, 3, 4]);
    host.spatial_upsert(10, 1.0, 2.0);
    assert_eq!(host.spatial_nearest_count(1.0, 2.0, 5.0), 1);
    assert!(host.physics_spawn_body(10, 1, 5.0, 0.0, 1.0));
    host.physics_step(0.016);
    let hit = host.physics_raycast(0.0, 0.0, 1.0, 0.0, 10.0);
    assert!(hit.hit);
    assert_eq!(hit.entity_id, 10);
    assert!(host.nav_find_path(0, 0, 2, 0).len() >= 6);
    assert_eq!(host.room_id(), "wit_room");

    // 3D Spatial & 3D Physics
    host.spatial3d_upsert(20, 1.0, 2.0, 3.0);
    assert_eq!(host.spatial3d_nearest_count(1.0, 2.0, 3.0, 5.0), 1);
    assert!(host.physics3d_spawn_body(20, 1, 5.0, 0.0, 0.0, 1.0));
    host.physics3d_step(0.016);
    let hit3d = host.physics3d_raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 10.0);
    assert!(hit3d.hit);
    assert_eq!(hit3d.entity_id, 20);

    // Targeted reliable send + room control
    host.send_to(42, true, vec![9, 9]);
    host.broadcast(false, vec![7, 7]);
    host.kick_player(42);
    host.finish_match(7);
    assert_eq!(host.kicked_players, vec![42]);
    assert_eq!(host.match_winner, Some(7));
    assert_eq!(host.outbound_deltas.len(), 3);
    assert_eq!(host.outbound_deltas[1].target_player, Some(42));
    assert!(host.outbound_deltas[1].reliable);
}
