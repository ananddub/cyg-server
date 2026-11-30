//! Wire encoding, bounds, caps and traps of the host bridge.

use engine_config::GameConfig;
use engine_webrtc_protocol::state::{kind, op, tag};

use crate::sync::{EntityVal, MAX_COLLECTION_ELEMENTS, MAX_ENTITY_FIELDS, MAX_MAP_KEY};
use crate::{SyncState, WasmRoom, WasmRuntime};

fn config() -> GameConfig {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg
}

fn try_room(wat: &str) -> Result<WasmRoom, crate::WasmError> {
    let rt = WasmRuntime::new(&config()).expect("runtime");
    let module = rt.compile_and_cache("wire", wat.as_bytes())?;
    WasmRoom::instantiate(&rt, &module, "wire-room", 1, 64)
}

fn room(wat: &str) -> WasmRoom {
    try_room(wat).expect("room")
}

/// Everything a late joiner receives, tags and all, in one buffer.
fn snapshot_of(state: &SyncState) -> Vec<u8> {
    state.snapshot(1).concat()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn every_value_kind_is_encoded_little_endian_with_its_kind_byte() {
    let cases: [(EntityVal, Vec<u8>); 10] = [
        (EntityVal::I32(-2), [&[kind::I32][..], &(-2i32).to_le_bytes()].concat()),
        (EntityVal::F32(1.5), [&[kind::F32][..], &1.5f32.to_le_bytes()].concat()),
        (EntityVal::Bool(true), vec![kind::BOOL, 1]),
        (EntityVal::Bool(false), vec![kind::BOOL, 0]),
        (EntityVal::Str("hé".into()), vec![kind::STR, 3, 0, b'h', 0xc3, 0xa9]),
        (EntityVal::Ref(0x0102_0304), vec![kind::REF, 4, 3, 2, 1]),
        (EntityVal::I64(i64::MIN), [&[kind::I64][..], &i64::MIN.to_le_bytes()].concat()),
        (EntityVal::U64(u64::MAX), [&[kind::U64][..], &u64::MAX.to_le_bytes()].concat()),
        (EntityVal::F64(-0.25), [&[kind::F64][..], &(-0.25f64).to_le_bytes()].concat()),
        (
            EntityVal::Vec2([1.0, 2.0]),
            [&[kind::VEC2][..], &1.0f32.to_le_bytes(), &2.0f32.to_le_bytes()].concat(),
        ),
    ];
    for (value, encoded) in cases {
        let mut state = SyncState::default();
        state.set_field(9, 4, true, false, value.clone());
        let mut expected = vec![op::UPSERT, 9, 0, 0, 0, 4];
        expected.extend_from_slice(&encoded);
        assert!(contains(&snapshot_of(&state), &expected), "{value:?}");
    }
    let mut state = SyncState::default();
    state.set_field(1, 0, true, false, EntityVal::Vec3([1.0, 2.0, 3.0]));
    let mut expected = vec![op::UPSERT, 1, 0, 0, 0, 0, kind::VEC3];
    for v in [1.0f32, 2.0, 3.0] {
        expected.extend_from_slice(&v.to_le_bytes());
    }
    assert!(contains(&snapshot_of(&state), &expected));
}

#[test]
fn collection_operations_have_exact_layouts() {
    let mut state = SyncState::default();
    state.map_set(3, "ab".into(), EntityVal::I32(7));
    state.array_set(4, 2, EntityVal::Bool(true));
    let bytes = snapshot_of(&state);
    assert!(contains(&bytes, &[op::MAP_SET, 3, 0, 0, 0, 2, 0, b'a', b'b', kind::I32, 7, 0, 0, 0]));
    assert!(contains(&bytes, &[op::ARRAY_SET, 4, 0, 0, 0, 2, 0, 0, 0, kind::BOOL, 1]));
}

#[test]
fn oversized_strings_are_cut_on_a_char_boundary() {
    let mut state = SyncState::default();
    // 'é' is two bytes: 65 535 bytes would split the last one.
    let text: String = "é".repeat(40_000);
    state.set_field(1, 0, true, false, EntityVal::Str(text.as_str().into()));
    let bytes = snapshot_of(&state);
    let at = bytes.iter().position(|&b| b == kind::STR).expect("string");
    let len = u16::from_le_bytes([bytes[at + 1], bytes[at + 2]]) as usize;
    assert_eq!(len, 65_534);
    assert!(std::str::from_utf8(&bytes[at + 3..at + 3 + len]).is_ok());
}

#[test]
fn removal_frame_is_exact_and_audience_is_sorted_past_inline_capacity() {
    let mut state = SyncState::default();
    state.set_field(1, 0, true, false, EntityVal::Ref(2));
    state.set_field(1, 1, true, true, EntityVal::Ref(2));
    // Entity 2 is private to whoever views entity 1: more than the inline four.
    for player in [9, 3, 7, 1, 8, 2] {
        state.view_add(player, 1);
    }
    let (frame, audience) = state.remove(2);
    assert_eq!(frame, [tag::STATE, op::REMOVE, 2, 0, 0, 0]);
    assert_eq!(audience.as_deref(), Some(&[1, 2, 3, 7, 8, 9][..]));
    // Public (or unknown) ids are announced to everyone.
    let (frame, audience) = state.remove(-5);
    assert_eq!(frame, [tag::STATE, op::REMOVE, 0xfb, 0xff, 0xff, 0xff]);
    assert!(audience.is_none());
}

#[test]
fn stamp_closes_a_payload_with_tick_and_server_ms() {
    let mut frame = vec![tag::STATE];
    crate::sync::stamp_state(&mut frame, -1, 0x0102_0304);
    assert_eq!(frame, [tag::STATE, op::TIME, 0xff, 0xff, 0xff, 0xff, 4, 3, 2, 1]);
    assert_eq!(frame.len(), 1 + crate::sync::STAMP_LEN);
}

#[test]
fn map_keys_over_the_limit_are_ignored() {
    let mut state = SyncState::default();
    state.map_set(1, "k".repeat(MAX_MAP_KEY + 1), EntityVal::I32(1));
    state.map_set(1, "k".repeat(MAX_MAP_KEY), EntityVal::I32(2));
    let bytes = snapshot_of(&state);
    assert!(contains(&bytes, &[op::MAP_SET, 1, 0, 0, 0, 0, 1])); // len 256 = 0x0100
    assert!(!contains(&bytes, &[1, 1, kind::I32, 1, 0, 0, 0]));
}

#[test]
fn array_growth_is_capped_and_an_oversized_index_changes_nothing() {
    let mut state = SyncState::default();
    state.array_set(1, MAX_COLLECTION_ELEMENTS as u32, EntityVal::I32(1));
    assert!(state.is_empty() || !contains(&snapshot_of(&state), &[op::ARRAY_SET]));
    state.array_set(1, MAX_COLLECTION_ELEMENTS as u32 - 1, EntityVal::I32(2));
    assert!(contains(&snapshot_of(&state), &[op::ARRAY_SET]));
    // Full: even one more element elsewhere is refused.
    state.map_set(2, "x".into(), EntityVal::I32(3));
    assert!(!contains(&snapshot_of(&state), &[op::MAP_SET, 2, 0, 0, 0]));
    // Truncating frees the budget again.
    state.array_truncate(1, 0);
    state.map_set(2, "x".into(), EntityVal::I32(3));
    assert!(contains(&snapshot_of(&state), &[op::MAP_SET, 2, 0, 0, 0]));
}

#[test]
fn field_count_is_capped_but_existing_fields_stay_writable() {
    let mut state = SyncState::default();
    for i in 0..MAX_ENTITY_FIELDS as i32 {
        state.set_field(i, 0, true, false, EntityVal::I32(0));
    }
    state.set_field(-1, 0, true, false, EntityVal::I32(1));
    let overflow = [op::UPSERT, 0xff, 0xff, 0xff, 0xff];
    assert!(!contains(&snapshot_of(&state), &overflow));
    state.set_field(0, 0, true, false, EntityVal::I32(42));
    assert!(contains(&snapshot_of(&state), &[op::UPSERT, 0, 0, 0, 0, 0, kind::I32, 42, 0, 0, 0]));
}

#[test]
fn a_collection_of_the_wrong_shape_is_left_alone() {
    let mut state = SyncState::default();
    state.map_set(1, "a".into(), EntityVal::I32(1));
    state.array_set(1, 0, EntityVal::I32(2));
    state.array_truncate(1, 0);
    let bytes = snapshot_of(&state);
    assert!(contains(&bytes, &[op::MAP_SET, 1, 0, 0, 0]));
    assert!(!contains(&bytes, &[op::ARRAY_SET]));
}

// Guest side: decoding `(kind, ptr, len)` elements out of linear memory.

/// `on_tick` runs one `host_map_set(1, key@0 len 1, KIND, ptr 16, LEN)`.
fn map_set_wat(kind: i32, ptr: i32, len: i32) -> String {
    format!(
        r#"(module
          (import "env" "host_map_set" (func $set (param i32 i32 i32 i32 i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 0) "k")
          (data (i32.const 16) "\01\02\03\04\05\06\07\08\09\0a\0b\0c")
          (func (export "on_tick") (param i32 f32)
            (call $set (i32.const 1) (i32.const 0) (i32.const 1)
                       (i32.const {kind}) (i32.const {ptr}) (i32.const {len}))))"#
    )
}

fn stored(wat: &str) -> bool {
    let mut room = room(wat);
    room.call_on_tick(1, 0.016).expect("a refused call is not a trap");
    room.state_snapshot(1).concat().windows(5).any(|w| w == [op::MAP_SET, 1, 0, 0, 0])
}

#[test]
fn guest_elements_need_exactly_enough_bytes() {
    let k = i32::from;
    for (kind, ok, short) in [
        (k(kind::I32), 4, 3),
        (k(kind::F32), 4, 2),
        (k(kind::REF), 4, 0),
        (k(kind::I64), 8, 7),
        (k(kind::U64), 8, 1),
        (k(kind::F64), 8, 4),
        (k(kind::VEC2), 8, 7),
        (k(kind::VEC3), 12, 11),
        (k(kind::BOOL), 1, 0),
    ] {
        assert!(stored(&map_set_wat(kind, 16, ok)), "kind {kind} with {ok} bytes");
        assert!(!stored(&map_set_wat(kind, 16, short)), "kind {kind} with {short} bytes");
    }
}

#[test]
fn guest_elements_reject_unknown_kinds_and_bad_pointers() {
    assert!(!stored(&map_set_wat(0, 16, 4)));
    assert!(!stored(&map_set_wat(99, 16, 4)));
    assert!(!stored(&map_set_wat(-1, 16, 4)));
    assert!(!stored(&map_set_wat(i32::from(kind::I32), -4, 4)));
    assert!(!stored(&map_set_wat(i32::from(kind::I32), 16, -4)));
    assert!(!stored(&map_set_wat(i32::from(kind::I32), 65_534, 4)));
    assert!(!stored(&map_set_wat(i32::from(kind::I32), i32::MAX, 4)));
}

#[test]
fn guest_keys_over_the_limit_or_out_of_memory_are_refused() {
    let long = MAX_MAP_KEY + 1;
    let wat = format!(
        r#"(module
          (import "env" "host_map_set" (func $set (param i32 i32 i32 i32 i32 i32)))
          (memory (export "memory") 1)
          (func (export "on_tick") (param i32 f32)
            (call $set (i32.const 1) (i32.const 0) (i32.const {long}) (i32.const 1) (i32.const 0) (i32.const 4))
            (call $set (i32.const 1) (i32.const 65535) (i32.const 8) (i32.const 1) (i32.const 0) (i32.const 4))))"#
    );
    assert!(!stored(&wat));
}

#[test]
fn guest_negative_array_index_is_ignored() {
    let wat = r#"(module
      (import "env" "host_array_set" (func $set (param i32 i32 i32 i32 i32)))
      (memory (export "memory") 1)
      (func (export "on_tick") (param i32 f32)
        (call $set (i32.const 1) (i32.const -1) (i32.const 1) (i32.const 0) (i32.const 4))))"#;
    let mut room = room(wat);
    room.call_on_tick(1, 0.016).unwrap();
    assert!(room.state_snapshot(1).is_empty());
}

#[test]
fn entity_remove_stamps_and_queues_one_reliable_frame() {
    let wat = r#"(module
      (import "env" "host_entity_remove" (func $rm (param i32)))
      (memory (export "memory") 1)
      (func (export "on_tick") (param i32 f32) (call $rm (i32.const 5))))"#;
    let mut room = room(wat);
    room.set_server_time(7, 0x0102);
    room.call_on_tick(7, 0.016).unwrap();
    let out = room.take_outbound();
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].data,
        [tag::STATE, op::REMOVE, 5, 0, 0, 0, op::TIME, 7, 0, 0, 0, 2, 1, 0, 0]
    );
}

#[test]
fn host_sync_timed_prefixes_time_and_sequence() {
    let wat = r#"(module
      (import "env" "host_sync_timed" (func $s (param i32 i32 i32 i32 i32 i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "\aa\bb")
      (func (export "on_tick") (param i32 f32)
        (call $s (i32.const 3) (i32.const 0x01020304) (i32.const 9) (i32.const 1)
                 (i32.const 0) (i32.const 2))))"#;
    let mut room = room(wat);
    room.call_on_tick(1, 0.016).unwrap();
    let out = room.take_outbound();
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].data,
        [tag::STATE_TIMED, 4, 3, 2, 1, 9, 0, 0, 0, 0xaa, 0xbb]
    );
}

#[test]
fn entity_upsert_caps_the_field_block_at_u16() {
    let wat = r#"(module
      (import "env" "host_entity_upsert" (func $u (param i32 i32 i32 i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "\01\02\03")
      (func (export "on_tick") (param i32 f32)
        (call $u (i32.const 6) (i32.const 1) (i32.const 0) (i32.const 3))))"#;
    let mut room = room(wat);
    room.call_on_tick(1, 0.016).unwrap();
    let out = room.take_outbound();
    assert_eq!(out[0].data, [tag::STATE, op::UPSERT, 6, 0, 0, 0, 3, 0, 1, 2, 3]);
}

#[test]
fn raycast_style_outputs_refuse_a_pointer_outside_memory() {
    let wat = r#"(module
      (import "env" "host_physics3d_position" (func $p (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (global (export "r") (mut i32) (i32.const 7))
      (func (export "on_tick") (param i32 f32)
        (global.set 0 (call $p (i32.const 1) (i32.const 65530)))))"#;
    // No physics world: the call reports "nothing" rather than trapping.
    room(wat).call_on_tick(1, 0.016).expect("no trap");
}

// Traps and registration.

#[test]
fn a_guest_trap_is_an_error_not_a_panic_and_the_room_stays_usable() {
    let wat = r#"(module
      (memory (export "memory") 1)
      (global $n (mut i32) (i32.const 0))
      (func (export "on_tick") (param i32 f32)
        (global.set $n (i32.add (global.get $n) (i32.const 1)))
        (if (i32.eq (global.get $n) (i32.const 1)) (then unreachable))))"#;
    let mut room = room(wat);
    assert!(room.call_on_tick(1, 0.016).is_err());
    assert!(room.call_on_tick(2, 0.016).is_ok());
}

/// Not an out-of-bounds load: that faults with SIGSEGV, which the `generator`
/// crate (pulled in by the shuttle tests of this same process) intercepts.
#[test]
fn arithmetic_traps_are_errors_too() {
    let wat = r#"(module
      (memory (export "memory") 1)
      (func (export "on_tick") (param i32 f32)
        (drop (i32.div_u (i32.const 1) (i32.sub (local.get 0) (local.get 0))))))"#;
    assert!(room(wat).call_on_tick(1, 0.016).is_err());
}

#[test]
fn memory_cannot_grow_past_the_configured_limit() {
    let wat = r#"(module
      (memory (export "memory") 1)
      (func (export "on_tick") (param i32 f32)
        (if (i32.ne (memory.grow (i32.const 60000)) (i32.const -1)) (then unreachable))))"#;
    room(wat).call_on_tick(1, 0.016).expect("growth is refused, not a trap");
}

#[test]
fn unknown_or_misnamed_imports_fail_to_instantiate() {
    let missing = r#"(module
      (import "env" "host_does_not_exist" (func))
      (memory (export "memory") 1))"#;
    assert!(try_room(missing).is_err());
    let wrong_module = r#"(module
      (import "other" "host_broadcast" (func (param i32 i32 i32)))
      (memory (export "memory") 1))"#;
    assert!(try_room(wrong_module).is_err());
    let wrong_signature = r#"(module
      (import "env" "host_broadcast" (func (param i32)))
      (memory (export "memory") 1))"#;
    assert!(try_room(wrong_signature).is_err());
}

#[test]
fn a_guest_without_optional_exports_still_runs_every_lifecycle_call() {
    let wat = r#"(module (memory (export "memory") 1))"#;
    let mut room = room(wat);
    room.call_on_create().unwrap();
    room.call_on_join(1).unwrap();
    room.call_on_tick(1, 0.016).unwrap();
    room.call_on_input(1, b"x").unwrap();
    room.call_on_leave(1, false).unwrap();
    room.call_on_drop(1).unwrap();
    room.call_on_reconnect(1).unwrap();
    room.call_on_dispose().unwrap();
    assert!(room.take_outbound().is_empty());
}

#[test]
fn every_host_import_name_is_registered_once() {
    let source = include_str!("host.rs");
    let mut names: Vec<&str> = source
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"host_"))
        .filter_map(|l| l.split('"').next())
        .collect();
    assert!(names.len() > 40, "found {}", names.len());
    let total = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), total, "a host function is registered twice");
}
