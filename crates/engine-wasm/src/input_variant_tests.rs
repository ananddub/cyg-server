//! Every typed-input variant a client sends must reach the guest's `on_input`.
//!
//! H1 regression: a frame whose first byte equals the message tag (`0x02`) was parsed as a named
//! message, so input variant index 2 was silently dropped.

use std::process::Command;

use cyg_client::ClientState;
use engine_config::GameConfig;
use engine_sdk::CygInput;

use crate::{WasmRoom, WasmRuntime};

/// `rust_guest`'s `Input` enum, same layout (`Move`=0, `Jump`=1, `Shoot`=2).
#[derive(Debug, PartialEq, CygInput)]
enum Input {
    Move { dx: f32, dy: f32 },
    Jump,
    Shoot { target: i32 },
}

fn build_guest() -> Vec<u8> {
    let guest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rust_guest");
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
    assert!(status.success(), "guest build failed");
    std::fs::read(target.join("wasm32-unknown-unknown/release/rust_guest.wasm")).expect("wasm")
}

/// The payload the server hands to the guest for an input the client sent: the frame body
/// after the 8-byte header (what `pump.rs` does for `Opcode::Input`).
fn wire_payload(client: &mut ClientState, input: &Input) -> Vec<u8> {
    let frame = client.encode_input(false, 0, &input.encode_input());
    frame[8..].to_vec()
}

#[test]
fn every_input_variant_reaches_on_input() {
    let wasm = build_guest();
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let rt = WasmRuntime::new(&cfg).expect("runtime");
    let module = rt.compile_and_cache("input-variants", &wasm).expect("compile");
    let mut room = WasmRoom::instantiate(&rt, &module, "input-variants", 1, 64).expect("instantiate");
    room.call_on_create().unwrap();
    let mut client = ClientState::new();

    // Shoot with targets 0..=2 reads as `[len u16][utf-8]` after the 0x02 tag: the old failure.
    let inputs = [
        Input::Move { dx: 1.0, dy: 2.0 },
        Input::Jump,
        Input::Shoot { target: 0 },
        Input::Shoot { target: 1 },
        Input::Shoot { target: 2 },
        Input::Shoot { target: 40_000 },
    ];
    for input in &inputs {
        let payload = wire_payload(&mut client, input);
        room.take_outbound();
        room.call_on_input(1, &payload).unwrap();
        let out = room.take_outbound();
        assert_eq!(out.len(), 1, "{input:?} never reached on_input; payload {payload:?}");
        // The room's `on_input` echoes what it got: the input bytes, without the wire tag.
        assert_eq!(payload[0], 0x0A, "client frames carry the input tag");
        assert!(out[0].data.ends_with(&payload[1..]), "{input:?}: echoed {:?}", out[0].data);
    }
}
