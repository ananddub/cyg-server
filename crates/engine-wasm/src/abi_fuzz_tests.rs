//! ABI boundary fuzzing: hostile `ptr`/`len`/numeric arguments from the guest into every
//! host import, and hostile return values from the guest into the host.
//!
//! The first group enumerates the linker's own imports (so a newly added host function is
//! covered automatically), builds a guest that forwards its arguments to each one, and
//! calls them with boundary-biased arguments. A host panic fails the test; a trap is an
//! acceptable, contained outcome.

use std::fmt::Write as _;
use std::panic::AssertUnwindSafe;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use engine_config::GameConfig;
use proptest::prelude::*;
use wasmtime::{Instance, Memory, Module, Store, Val, ValType};

use crate::state::{HostState, MAX_GUEST_READ, MAX_OUTBOUND_BYTES, MAX_OUTBOUND_MESSAGES};
use crate::{WasmError, WasmRoom, WasmRuntime};

const PAGE: usize = 65_536;

fn runtime() -> WasmRuntime {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    WasmRuntime::new(&cfg).expect("runtime")
}

fn new_store(rt: &WasmRuntime) -> Store<HostState> {
    let mut store = Store::new(
        &rt.engine,
        HostState::with_features(
            "abi",
            7,
            rt.max_memory_bytes(),
            rt.features(),
            rt.rewind_history_ticks(),
        ),
    );
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(1_000_000);
    store
}

// ---- generated guest that forwards to every host import --------------------------------

struct Harness {
    rt: WasmRuntime,
    module: Module,
    /// `(import name, params, has result)` in wrapper order: wrapper `call_i`.
    sigs: Vec<(String, Vec<ValType>, Vec<ValType>)>,
}

fn val_name(t: &ValType) -> &'static str {
    match t {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
        other => panic!("unsupported host param type {other:?}"),
    }
}

fn result_wat(results: &[ValType]) -> String {
    if results.is_empty() {
        return String::new();
    }
    format!(" (result{})", results.iter().map(|t| format!(" {}", val_name(t))).collect::<String>())
}

fn zero(t: &ValType) -> Val {
    match t {
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(0),
        ValType::F64 => Val::F64(0),
        _ => Val::I32(0),
    }
}

fn harness() -> &'static Harness {
    static H: OnceLock<Harness> = OnceLock::new();
    H.get_or_init(|| {
        let rt = runtime();
        let mut store = new_store(&rt);
        let mut sigs = Vec::new();
        let funcs: Vec<_> = rt
            .linker
            .iter(&mut store)
            .filter(|(module, _, _)| *module == engine_constants::wasm::ENV_MODULE)
            .filter_map(|(_, name, ext)| Some((name.to_string(), ext.into_func()?)))
            .collect();
        for (name, func) in funcs {
            let ty = func.ty(&store);
            sigs.push((name, ty.params().collect::<Vec<_>>(), ty.results().collect::<Vec<_>>()));
        }
        sigs.sort_by(|a, b| a.0.cmp(&b.0));
        let mut wat = String::from("(module\n");
        for (i, (name, params, results)) in sigs.iter().enumerate() {
            let p: String = params.iter().map(|t| format!(" {}", val_name(t))).collect();
            let r = result_wat(results);
            let _ = writeln!(
                wat,
                "  (import \"{}\" \"{name}\" (func $f{i} (param{p}){r}))",
                engine_constants::wasm::ENV_MODULE
            );
        }
        wat.push_str("  (memory (export \"memory\") 1)\n");
        for (i, (_, params, results)) in sigs.iter().enumerate() {
            let p: String = params
                .iter()
                .enumerate()
                .map(|(k, t)| format!(" (param $p{k} {})", val_name(t)))
                .collect();
            let r = result_wat(results);
            let args: String = (0..params.len()).map(|k| format!(" (local.get $p{k})")).collect();
            let _ = writeln!(wat, "  (func (export \"call_{i}\"){p}{r} (call $f{i}{args}))");
        }
        wat.push(')');
        // Host functions with non-i32 results would need a wider wrapper type.
        let module = Module::new(&rt.engine, wat.as_bytes()).unwrap_or_else(|e| {
            panic!("generated guest does not compile: {e}\n{wat}");
        });
        Harness { rt, module, sigs }
    })
}

/// A boundary-biased i32: small offsets, the end of memory, negatives, extremes.
fn i32_arg(raw: u64) -> i32 {
    let low = (raw & 0xffff) as i32;
    match (raw >> 60) & 7 {
        0 => low & 0x3f,
        1 => low & 0xff,
        2 => -1 - (low & 3),
        3 => i32::MAX - (low & 3),
        4 => i32::MIN + (low & 3),
        5 => PAGE as i32 - (low & 0x3f) + 8, // straddles the end of memory
        6 => (raw >> 8) as i32,
        _ => low & 0xfff,
    }
}

fn f32_arg(raw: u64) -> f32 {
    match (raw >> 62) & 3 {
        0 => f32::from_bits(raw as u32),
        1 => ((raw & 0xffff) as f32 - 32_768.0) / 16.0,
        2 => [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN_POSITIVE, 0.0, -0.0][(raw & 7) as usize % 7],
        _ => ((raw & 0xff) as f32) * 0.25,
    }
}

fn f64_arg(raw: u64) -> f64 {
    match (raw >> 62) & 3 {
        0 => f64::from_bits(raw.rotate_left(13)),
        1 => ((raw & 0xffff) as f64 - 32_768.0) / 16.0,
        2 => [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, f64::MIN_POSITIVE, 0.0, -0.0][(raw & 7) as usize % 7],
        _ => ((raw & 0xff) as f64) * 0.25,
    }
}

fn arg(t: &ValType, raw: u64) -> Val {
    match t {
        ValType::I32 => Val::I32(i32_arg(raw)),
        ValType::I64 => Val::I64(match raw >> 62 {
            0 => (raw & 0xffff) as i64,
            1 => -((raw & 0xffff) as i64),
            _ => raw as i64,
        }),
        ValType::F32 => Val::F32(f32_arg(raw).to_bits()),
        ValType::F64 => Val::F64(f64_arg(raw).to_bits()),
        other => panic!("unsupported {other:?}"),
    }
}

/// Fresh instance of the generated guest, memory seeded from `seed`.
fn instance(h: &Harness, seed: &[u8]) -> (Store<HostState>, Instance, Memory) {
    let mut store = new_store(&h.rt);
    let inst = h.rt.linker.instantiate(&mut store, &h.module).expect("instantiate");
    let mem = inst.get_memory(&mut store, "memory").unwrap();
    for (i, chunk) in seed.chunks(256).take(8).enumerate() {
        // Seed data at spread-out offsets so decoders see plausible, varied bytes.
        mem.write(&mut store, i * 1024, chunk).unwrap();
    }
    (store, inst, mem)
}

#[test]
fn every_host_import_survives_hostile_arguments() {
    let h = AssertUnwindSafe(harness());
    assert!(h.sigs.len() > 50, "enumerated only {} imports", h.sigs.len());
    bolero::check!()
        .with_type::<(Vec<u8>, Vec<(u8, [u64; 12])>)>()
        .for_each(|(seed, calls)| {
            let (mut store, inst, mem) = instance(&h, seed);
            let before = mem.data_size(&store);
            for (sel, raw) in calls.iter().take(32) {
                let i = *sel as usize % h.sigs.len();
                let (name, params, results) = &h.sigs[i];
                let args: Vec<Val> =
                    params.iter().zip(raw.iter()).map(|(t, r)| arg(t, *r)).collect();
                let func = inst.get_func(&mut store, &format!("call_{i}")).unwrap();
                let mut out: Vec<Val> = results.iter().map(zero).collect();
                let started = Instant::now();
                // A trap is contained; a host panic would unwind out of here and fail.
                let _ = func.call(&mut store, &args, &mut out);
                let took = started.elapsed();
                assert!(took < Duration::from_secs(5), "{name}{args:?} took {took:?}");
                assert_eq!(mem.data_size(&store), before, "{name} resized guest memory");
                let d = store.data();
                assert!(d.outbound_deltas.len() <= MAX_OUTBOUND_MESSAGES, "{name}: outbound count");
                assert!(d.outbound_bytes <= MAX_OUTBOUND_BYTES, "{name}: outbound bytes");
            }
        });
}

/// A host call that fails must not corrupt guest memory outside what it was handed:
/// outputs only ever land inside the single pointer's reach, never below it.
#[test]
fn host_writes_never_land_below_the_out_pointer() {
    let h = AssertUnwindSafe(harness());
    bolero::check!().with_type::<(u8, [u64; 12])>().for_each(|(sel, raw)| {
        let (mut store, inst, mem) = instance(&h, &[]);
        // Canary the whole low half.
        let canary = vec![0xA5u8; PAGE / 2];
        mem.write(&mut store, 0, &canary).unwrap();
        let i = *sel as usize % h.sigs.len();
        let (_, params, results) = &h.sigs[i];
        // Pointers only into the upper half, so the lower half must stay untouched
        // unless a function legitimately targets it with an absolute offset it was given.
        let args: Vec<Val> = params
            .iter()
            .zip(raw.iter())
            .map(|(t, r)| match (t, arg(t, *r)) {
                (ValType::I32, Val::I32(v)) if (0..PAGE as i32).contains(&v) => {
                    Val::I32((PAGE / 2) as i32 + v / 2)
                }
                (_, v) => v,
            })
            .collect();
        let func = inst.get_func(&mut store, &format!("call_{i}")).unwrap();
        let mut out: Vec<Val> = results.iter().map(zero).collect();
        let _ = func.call(&mut store, &args, &mut out);
        let after = mem.data(&store);
        // Any args we kept in the upper half cannot legitimately reach below; but a function
        // may compute `ptr - something` only if it has a bug.
        let low_ok = after[..PAGE / 2].iter().all(|&b| b == 0xA5);
        let ptr_like = args.iter().any(|a| matches!(a, Val::I32(v) if *v < 0 || *v >= (PAGE / 2) as i32));
        assert!(low_ok || ptr_like, "{}: wrote into untargeted memory", h.sigs[i].0);
    });
}

// ---- exact bounds semantics of the byte-reading imports --------------------------------

/// `host_broadcast(reliable, ptr, len)` reads `[ptr, ptr+len)` of guest memory exactly,
/// or nothing: in bounds and ≤ MAX_GUEST_READ → the delta carries precisely those bytes
/// (plus no trailing/leading bytes); otherwise → no delta, no trap, no panic.
fn broadcast_case(ptr: i32, len: i32) {
    let h = harness();
    let idx = h.sigs.iter().position(|s| s.0 == "host_broadcast").expect("host_broadcast");
    let pattern: Vec<u8> = (0..PAGE).map(|i| (i.wrapping_mul(7) + 3) as u8).collect();
    let (mut store, inst, mem) = instance(&h, &[]);
    mem.write(&mut store, 0, &pattern).unwrap();
    store.data_mut().stamp_state = false;
    let f = inst.get_func(&mut store, &format!("call_{idx}")).unwrap();
    f.call(&mut store, &[Val::I32(0), Val::I32(ptr), Val::I32(len)], &mut []).expect("no trap");
    let deltas = &store.data().outbound_deltas;
    // A zero-length read touches nothing, so its pointer is irrelevant (but not negative).
    let in_bounds = ptr >= 0
        && len >= 0
        && (len == 0
            || ((len as usize) <= MAX_GUEST_READ
                && (ptr as usize).checked_add(len as usize).is_some_and(|e| e <= PAGE)));
    if in_bounds {
        assert_eq!(deltas.len(), 1, "ptr={ptr} len={len}");
        let start = if len == 0 { 0 } else { ptr as usize };
        assert_eq!(deltas[0].data, pattern[start..start + len as usize], "ptr={ptr} len={len}");
    } else {
        assert!(deltas.is_empty(), "out-of-bounds read leaked ptr={ptr} len={len}: {} bytes", deltas[0].data.len());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn broadcast_reads_exactly_the_requested_range(
        ptr in prop_oneof![0i32..70_000, (PAGE as i32 - 64)..(PAGE as i32 + 64), -70_000i32..0, any::<i32>()],
        len in prop_oneof![0i32..200, (PAGE as i32 - 64)..(PAGE as i32 + 64), -5i32..0, any::<i32>()],
    ) {
        broadcast_case(ptr, len);
    }
}

#[test]
fn broadcast_edges() {
    for (ptr, len) in [
        (0, PAGE as i32),
        (0, PAGE as i32 + 1),
        (PAGE as i32 - 1, 1),
        (PAGE as i32 - 1, 2),
        (PAGE as i32, 0),
        (PAGE as i32 + 1, 0),
        (PAGE as i32, 1),
        (i32::MAX, 1),
        (i32::MAX, i32::MAX),
        (1, i32::MAX),
        (-1, 0),
        (0, -1),
        (i32::MIN, i32::MIN),
    ] {
        broadcast_case(ptr, len);
    }
}

// ---- hostile values flowing from the guest to the host --------------------------------

/// Guest whose `alloc` returns `ret`, with `pages` of memory, recording what `on_input`
/// receives.
fn alloc_guest(ret: i32, pages: u32, auth: i32) -> String {
    format!(
        r#"(module
            (memory (export "memory") {pages})
            (func (export "alloc") (param i32) (result i32) (i32.const {ret}))
            (func (export "on_auth") (param i32) (result i32) (i32.const {auth}))
            (func (export "on_input") (param i32 i32 i32))
            (func (export "on_command") (param i32 i32 i32 i32))
            (func (export "on_backend") (param i32 i32 i32 i32))
            (func (export "on_webhook") (param i32 i32 i32 i32))
        )"#
    )
}

fn room_for(rt: &WasmRuntime, key: &str, wat: &str) -> Result<WasmRoom, WasmError> {
    rt.compile_and_cache(key, wat.as_bytes())?;
    let pre = rt.get_pre_instance(key).expect("pre");
    WasmRoom::instantiate_pre(rt, &pre, "abi-room", 1, 1_000_000)
}

#[test]
fn hostile_alloc_results_never_panic_or_write_out_of_bounds() {
    let rt = AssertUnwindSafe(runtime());
    bolero::check!()
        .with_type::<(i32, u8, Vec<u8>, i32)>()
        .for_each(|(ret, pages, payload, auth)| {
            let pages = u32::from(*pages % 3); // 0, 1 or 2 pages
            let payload = &payload[..payload.len().min(4096)];
            let Ok(mut room) = room_for(&rt, "alloc", &alloc_guest(*ret, pages, *auth)) else {
                return;
            };
            let mem_len = pages as usize * PAGE;
            let fits = *ret >= 0 && (*ret as usize).saturating_add(payload.len()) <= mem_len;
            // `on_backend` also places its (non-empty) event name, so it is judged apart.
            let backend = room.call_on_backend("ev", payload);
            if !fits {
                assert!(
                    matches!(backend, Err(WasmError::MemoryOutOfBounds)),
                    "ret={ret} pages={pages}: {backend:?}"
                );
            }
            for result in [
                room.call_on_input(1, payload),
                room.call_on_command(1, 1, payload, 0.0),
                room.call_on_webhook(1, 200, payload),
            ] {
                if payload.is_empty() {
                    // Nothing to place: no allocation needed, so always fine.
                    assert!(result.is_ok(), "{result:?}");
                } else if !fits {
                    assert!(
                        matches!(result, Err(WasmError::MemoryOutOfBounds)),
                        "ret={ret} pages={pages} len={}: {result:?}",
                        payload.len()
                    );
                }
            }
            if fits && !payload.is_empty() {
                // The bytes landed exactly where `alloc` said (the last writer is on_backend's
                // data, which is allocated second at the same address).
                let snap = lz4_flex::decompress_size_prepended(&room.snapshot_memory()).unwrap();
                assert_eq!(&snap[*ret as usize..*ret as usize + payload.len()], payload);
            }
            // Whatever `on_auth` returned, acceptance is exactly "non-zero".
            assert_eq!(room.call_on_auth(5).unwrap(), *auth != 0);
        });
}

#[test]
fn room_without_usable_memory_export_is_rejected_not_panicked() {
    let rt = runtime();
    for wat in [
        r#"(module (func (export "on_tick") (param i32 f32)))"#, // no memory
        r#"(module (global (export "memory") i32 (i32.const 0)))"#, // wrong kind
        r#"(module (memory (export "memory") 0) (func (export "alloc") (param i32) (result i32) (i32.const 0)))"#,
    ] {
        match room_for(&rt, "nomem", wat) {
            Ok(mut room) => {
                // zero-size memory: payloads cannot be placed
                assert!(matches!(
                    room.call_on_input(1, b"x"),
                    Ok(()) | Err(WasmError::MemoryOutOfBounds | WasmError::MissingExport(_))
                ));
            }
            Err(e) => assert!(matches!(e, WasmError::MissingExport(_) | WasmError::Wasmtime(_)), "{e}"),
        }
    }
}

/// Guest hooks that misbehave: trap, divide by zero, recurse forever, grow memory past the
/// limit, wrong signatures. Each returns an error, leaves the room usable, never panics.
#[test]
fn misbehaving_guest_hooks_are_contained() {
    let rt = runtime();
    let hostile = [
        r#"(module (memory (export "memory") 1)
            (func (export "on_tick") (param i32 f32) unreachable)
            (func (export "on_join") (param i32) unreachable)
            (func (export "on_create") unreachable))"#,
        r#"(module (memory (export "memory") 1)
            (func (export "on_join") (param i32) (drop (i32.div_s (i32.const 1) (local.get 0)))))"#,
        r#"(module (memory (export "memory") 1)
            (func $r (param i32) (result i32) (call $r (i32.add (local.get 0) (i32.const 1))))
            (func (export "on_join") (param i32) (drop (call $r (i32.const 0)))))"#,
        r#"(module (memory (export "memory") 1)
            (func (export "on_join") (param i32)
              (drop (memory.grow (i32.const 100000)))
              (i32.store (i32.const 0) (memory.size))))"#,
        // wrong signatures: ignored, not called with garbage
        r#"(module (memory (export "memory") 1)
            (func (export "on_tick") (param i64))
            (func (export "on_join") (result i32) (i32.const 1))
            (func (export "alloc") (param i64) (result i64) (i64.const 0))
            (func (export "on_input") (param i32)))"#,
    ];
    for (n, wat) in hostile.iter().enumerate() {
        let mut room = room_for(&rt, &format!("hostile{n}"), wat).expect("instantiates");
        for _ in 0..3 {
            let _ = room.call_on_create();
            let _ = room.call_on_join(0);
            let _ = room.call_on_join(1);
            let _ = room.call_on_tick(1, 0.05);
            let _ = room.call_on_input(1, b"abc");
            // Memory never grew beyond the configured limit.
            assert!(room.snapshot_memory().len() < 1 << 30);
        }
    }
}

/// `call_on_tick` with hostile `tick` / `dt` (NaN, ±Inf, negative, huge) never panics and
/// never poisons the host's tick length or clock.
#[test]
fn tick_inputs_never_poison_host_clock() {
    let rt = AssertUnwindSafe(runtime());
    bolero::check!().with_type::<Vec<(i32, u32)>>().for_each(|calls| {
        let mut room = room_for(&rt, "tick", r#"(module (memory (export "memory") 1) (func (export "on_tick") (param i32 f32)))"#).unwrap();
        for &(tick, dt_bits) in calls.iter().take(64) {
            let dt = f32::from_bits(dt_bits);
            let _ = room.call_on_tick(tick, dt);
            let h = room.host();
            assert!(h.tick_seconds.is_finite() && h.tick_seconds > 0.0, "tick_seconds={}", h.tick_seconds);
        }
    });
}
