//! Native vs wasm32 (wasmtime) determinism parity.
//!
//! The same `sim.rs` source runs natively and as a wasm32 guest. After every
//! tick the FNV state hashes (NaNs canonicalised, fixed RNG and iteration
//! order) must be bit-identical, across proptest-generated input sequences
//! whose floats cover arbitrary bit patterns (NaN payloads, infs, subnormals).

#[path = "fixtures/parity_guest/src/sim.rs"]
mod sim;

use proptest::prelude::*;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use wasmtime::{Config, Engine, Instance, Module, Store, TypedFunc};

fn wasm_bytes() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parity_guest");
        let target = std::env::temp_dir().join("cyg_parity_guest_target");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&target)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .status()
            .expect("run cargo");
        assert!(status.success(), "parity guest build failed");
        std::fs::read(target.join("wasm32-unknown-unknown/release/parity_guest.wasm"))
            .expect("parity guest wasm")
    })
}

struct Guest {
    store: Store<()>,
    init: TypedFunc<u64, ()>,
    step: TypedFunc<(u32, f32, f32), ()>,
    hash: TypedFunc<(), u64>,
}

fn guest() -> Guest {
    let mut cfg = Config::new();
    cfg.cranelift_nan_canonicalization(true);
    let engine = Engine::new(&cfg).expect("engine");
    let module = Module::new(&engine, wasm_bytes()).expect("module");
    let mut store = Store::new(&engine, ());
    let inst = Instance::new(&mut store, &module, &[]).expect("instantiate");
    Guest {
        init: inst.get_typed_func(&mut store, "sim_init").unwrap(),
        step: inst.get_typed_func(&mut store, "sim_step").unwrap(),
        hash: inst.get_typed_func(&mut store, "sim_hash").unwrap(),
        store,
    }
}

fn assert_parity(g: &mut Guest, seed: u64, inputs: &[(u32, u32, u32)]) {
    let mut native = sim::Sim::new(seed);
    g.init.call(&mut g.store, seed).unwrap();
    assert_eq!(native.hash(), g.hash.call(&mut g.store, ()).unwrap(), "initial hash");
    for (t, &(k, a, b)) in inputs.iter().enumerate() {
        let (a, b) = (f32::from_bits(a), f32::from_bits(b));
        native.step(k, a, b);
        g.step.call(&mut g.store, (k, a, b)).unwrap();
        let (n, w) = (native.hash(), g.hash.call(&mut g.store, ()).unwrap());
        assert_eq!(n, w, "tick {t} diverged (kind={k} a={a:?} b={b:?}): native={n:#x} wasm={w:#x}");
    }
}

fn float_bits() -> impl Strategy<Value = u32> {
    prop_oneof![
        4 => any::<u32>(),
        1 => Just(f32::NAN.to_bits()),
        1 => Just(0x7fa0_0001),
        1 => Just(f32::INFINITY.to_bits()),
        1 => Just(f32::NEG_INFINITY.to_bits()),
        1 => Just(0u32),
        1 => Just(0x8000_0000u32),
        2 => (-1000.0f32..1000.0).prop_map(f32::to_bits),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 2 } else { 64 }))]
    #[test]
    fn native_and_wasm32_hash_identically_every_tick(
        seed in any::<u64>(),
        inputs in prop::collection::vec((any::<u32>(), float_bits(), float_bits()), 1..200),
    ) {
        let mut g = guest();
        assert_parity(&mut g, seed, &inputs);
    }
}

#[test]
fn nan_canonicalisation_masks_payload_but_not_value() {
    let mut a = sim::Sim::new(7);
    let mut b = sim::Sim::new(7);
    a.step(0, f32::from_bits(0x7fc0_0000), 0.0);
    b.step(0, f32::from_bits(0xffa0_1234), 0.0);
    assert_eq!(a.hash(), b.hash(), "NaN payload must not change the hash");
    let mut c = sim::Sim::new(7);
    c.step(0, 1.0, 0.0);
    assert_ne!(a.hash(), c.hash());
}
