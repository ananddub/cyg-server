use super::*;
use engine_bus::clock::mono_ns;
use engine_bus::{InputMsg, SimCommand, Via};
use engine_config::GameConfig;
use std::time::Duration;

#[test]
fn host_boot_bind_peer_tick_and_graceful_shutdown() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.tick_rate = 100;
    cfg.watchdog.enabled = true;

    let host = GameHost::boot(cfg).unwrap();

    let wat_bytes = wat::parse_str(
        r#"
        (module
          (import "env" "host_send_delta" (func $send_delta (param i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 0) "\aa\bb\cc\dd")
          (func (export "on_tick") (param i32 f32)
            (call $send_delta (i32.const 0) (i32.const 4))
          )
        )
        "#,
    )
    .unwrap();
    host.wasm.compile_and_cache("default", &wat_bytes).unwrap();
    host.start_simulation(Some("default".into()));

    // 1. BindPeer via Bus -> oneshot reply
    let (reply_tx, reply_rx) = oneshot::channel();
    host.bus
        .commands
        .tx
        .send(SimCommand::BindPeer {
            peer_id: "peer_1".into(),
            room: "arena_1".into(),
            reply: reply_tx,
        })
        .unwrap();

    let player_id = reply_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(player_id, 1);

    // 2. Push an input & receive outbound WASM delta frame
    host.bus.inputs.push(InputMsg {
        player_id,
        seq: 1,
        payload: [0u8; 20],
        arrival_ns: mono_ns(),
        via: Via::NativeUdp,
    });

    let delta = host
        .bus
        .deltas
        .rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(delta.peer_id, "peer_1");
    assert_eq!(&delta.bytes[..], &[0xaa, 0xbb, 0xcc, 0xdd]);

    // 3. Snapshot fetch via Bus
    let snap = host
        .bus
        .fetch_snapshot("arena_1", Duration::from_secs(2))
        .expect("room snapshot");
    assert_eq!(snap.room, "arena_1");
    assert!(!snap.bytes.is_empty());

    // 4. Telemetry recorded ticks & clean shutdown
    assert!(host.telemetry.summary().count >= 1);
    host.shutdown();
    assert!(host.bus.is_draining());
}

#[test]
fn host_boot_rejects_weak_secrets_on_public_bind() {
    let mut cfg = GameConfig::default();
    cfg.control.bind_addr = "0.0.0.0".into();
    let err = GameHost::boot(cfg).err().expect("must fail security audit");
    assert!(matches!(err, ServerError::SecurityAudit(5)));
}

#[tokio::test]
async fn live_udp_netcode_roundtrip_client_to_wasm_and_back() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.tick_rate = 100;

    let host = GameHost::boot(cfg).unwrap();

    // Guest WASM echoes received input bytes straight back as an outbound delta
    let echo_wat = wat::parse_str(
        r#"
        (module
          (import "env" "host_send_delta" (func $send_delta (param i32 i32)))
          (memory (export "memory") 1)
          (func (export "alloc") (param $len i32) (result i32)
            (i32.const 1024)
          )
          (func (export "on_input") (param $pid i32) (param $ptr i32) (param $len i32)
            (call $send_delta (local.get $ptr) (local.get $len))
          )
        )
        "#,
    )
    .unwrap();
    host.wasm.compile_and_cache("echo", &echo_wat).unwrap();
    host.start_simulation(Some("echo".into()));

    let server_udp = std::sync::Arc::new(
        engine_net::UdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536).unwrap(),
    );
    let server_addr = server_udp.local_addr();

    let pump = tokio::spawn(run_udp_pump(
        server_udp,
        host.bus.clone(),
        host.peers.clone(),
        "arena_live".into(),
        host.supervisor.shutdown_flag(),
    ));

    // Real UDP client sends Opcode::Input frame
    let client = engine_net::UdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536).unwrap();
    let mut scratch = bytes::BytesMut::new();
    let pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        0,
        7,
        1,
        b"wsad-move",
        &mut scratch,
    );
    client.send_to(server_addr, &pkt).await.unwrap();

    // Receive live Opcode::Delta packet back from WASM -> Sim -> Bus -> NetPump -> UDP
    let mut buf = [0u8; engine_webrtc_protocol::MAX_FRAME];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buf))
        .await
        .expect("timed out waiting for live UDP delta")
        .unwrap();

    let (hdr, body) = engine_webrtc_protocol::decode_frame(&buf[..n]).unwrap();
    assert_eq!(hdr.opcode().unwrap(), engine_webrtc_protocol::Opcode::Delta);
    assert_eq!(&body[..9], b"wsad-move");

    host.shutdown();
    let _ = pump.await;
}
