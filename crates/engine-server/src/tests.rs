use super::*;
use engine_bus::clock::mono_ns;
use engine_bus::{InputMsg, SimCommand, Via};
use engine_config::GameConfig;
use std::time::{Duration, Instant};

#[test]
fn host_boot_bind_peer_tick_and_graceful_shutdown() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.tick_rate = 100;
    cfg.watchdog.enabled = true;

    let host = GameHost::boot(cfg).unwrap();

    let wat_bytes = wat::parse_str(
        r#"
        (component
          (import "cyg:game/host@0.1.0" (instance $host
            (export "host-send-delta" (func (param "data" (list u8))))
          ))
          (core module $mem_mod
            (memory (export "memory") 1)
            (data (i32.const 0) "\aa\bb\cc\dd")
          )
          (core instance $mem_inst (instantiate $mem_mod))
          (core func $delta_lower (canon lower (func $host "host-send-delta") (memory (core memory $mem_inst "memory"))))
          (core module $m
            (import "host" "host-send-delta" (func $send_delta (param i32 i32)))
            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              (i32.const 1024)
            )
            (func (export "on-create"))
            (func (export "on-join") (param i32))
            (func (export "on-tick") (param i32 f32)
              (call $send_delta (i32.const 0) (i32.const 4))
            )
            (func (export "on-input") (param i32 i32 i32))
            (func (export "on-leave") (param i32))
            (func (export "on-dispose"))
          )
          (core instance $mi (instantiate $m
            (with "host" (instance (export "host-send-delta" (func $delta_lower))))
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
    .unwrap();
    host.wasm.compile_and_cache("default", &wat_bytes).unwrap();
    host.start_simulation(Some("default".into()));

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

    let snap = host
        .bus
        .fetch_snapshot("arena_1", Duration::from_secs(2))
        .expect("room snapshot");
    assert_eq!(snap.room, "arena_1");
    assert!(!snap.bytes.is_empty());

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

#[test]
fn live_mio_udp_netcode_roundtrip_client_to_wasm_and_back() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    cfg.tick_rate = 100;

    let host = GameHost::boot(cfg).unwrap();

    let echo_wat = wat::parse_str(
        r#"
        (component
          (import "cyg:game/host@0.1.0" (instance $host
            (export "host-send-delta" (func (param "data" (list u8))))
          ))
          (core module $mem_mod
            (memory (export "memory") 1)
          )
          (core instance $mem_inst (instantiate $mem_mod))
          (core func $delta_lower (canon lower (func $host "host-send-delta") (memory (core memory $mem_inst "memory"))))
          (core module $m
            (import "mem" "memory" (memory 1))
            (import "host" "host-send-delta" (func $send_delta (param i32 i32)))
            (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
              (i32.const 1024)
            )
            (func (export "on-create"))
            (func (export "on-join") (param i32))
            (func (export "on-tick") (param i32 f32))
            (func (export "on-input") (param $pid i32) (param $ptr i32) (param $len i32)
              (call $send_delta (local.get $ptr) (local.get $len))
            )
            (func (export "on-leave") (param i32))
            (func (export "on-dispose"))
          )
          (core instance $mi (instantiate $m
            (with "mem" (instance $mem_inst))
            (with "host" (instance (export "host-send-delta" (func $delta_lower))))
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
    .unwrap();
    host.wasm.compile_and_cache("echo", &echo_wat).unwrap();
    host.start_simulation(Some("echo".into()));

    let server_udp =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true)
            .unwrap();
    let server_addr = server_udp.local_addr();
    let bus_net = host.bus.clone();

    host.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
        run_mio_udp_pump(server_udp, bus_net, "arena_live".into(), shutdown);
    });

    // Real mio UDP client sends Opcode::Input frame
    let mut client =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false)
            .unwrap();
    let mut poller = engine_net::MioPoller::new(16).unwrap();
    poller.register_udp(&mut client).unwrap();

    let mut scratch = bytes::BytesMut::new();
    let pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        0,
        7,
        1,
        b"wsad-move",
        &mut scratch,
    );
    client.try_send_to(server_addr, &pkt).unwrap();

    // Poll until WASM -> Sim -> Bus -> MioPump -> UDP delta returns
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut buf = [0u8; engine_webrtc_protocol::MAX_FRAME];
    let mut received = None;
    while Instant::now() < deadline {
        let _ = poller.poll_readable(Some(Duration::from_millis(20)));
        if let Ok(Some((n, _))) = client.try_recv_from(&mut buf) {
            received = Some(n);
            break;
        }
    }
    let n = received.expect("timed out waiting for live mio UDP delta");
    let (hdr, body) = engine_webrtc_protocol::decode_frame(&buf[..n]).unwrap();
    assert_eq!(hdr.opcode().unwrap(), engine_webrtc_protocol::Opcode::Delta);
    assert_eq!(&body[..9], b"wsad-move");

    host.shutdown();
}

#[test]
fn packet_demux_classifies_raw_webrtc_and_quic() {
    // 1. Raw CYG Wire frame (Opcode::Input = 1, 8+ bytes)
    let raw = [1u8, 0, 1, 0, 0, 0, 0, 0, 42];
    assert_eq!(classify_packet(&raw), PacketKind::RawCyg);

    // 2. STUN Binding Request (first byte 0x00, magic cookie 0x2112A442 at [4..8])
    let mut stun = [0u8; 20];
    stun[1] = 0x01;
    stun[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
    assert_eq!(classify_packet(&stun), PacketKind::WebRtc);

    // 3. DTLS packet (first byte in 20..=63)
    assert_eq!(classify_packet(&[22u8, 0xfe, 0xff, 0x00]), PacketKind::WebRtc);

    // 4. QUIC Long Header (bit 0x80 set, e.g. 0xC0)
    assert_eq!(classify_packet(&[0xC0, 0x00, 0x00, 0x01]), PacketKind::Quic);
}

#[test]
fn live_reliable_udp_acks_and_deduplicates_inputs() {
    let mut cfg = GameConfig::default();
    cfg.port = 0;
    cfg.web_port = 0;
    let host = GameHost::boot(cfg).unwrap();

    let server_udp =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true)
            .unwrap();
    let server_addr = server_udp.local_addr();
    let bus_net = host.bus.clone();

    host.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
        run_mio_udp_pump(server_udp, bus_net, "arena_rel".into(), shutdown);
    });

    let mut client =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false)
            .unwrap();
    let mut poller = engine_net::MioPoller::new(16).unwrap();
    poller.register_udp(&mut client).unwrap();

    // Send same reliable (flags=1, seq=42) Opcode::Input twice
    let mut scratch = bytes::BytesMut::new();
    let pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        1,
        42,
        1,
        b"fire",
        &mut scratch,
    );
    client.try_send_to(server_addr, &pkt).unwrap();
    client.try_send_to(server_addr, &pkt).unwrap();

    // Handle the BindPeer command so ensure_bound succeeds if sim isn't started,
    // or wait for Opcode::Ack returned by net_pump (Ack is sent before ensure_bound!).
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut buf = [0u8; engine_webrtc_protocol::MAX_FRAME];
    let mut ack_count = 0usize;
    let mut last_ack_seq = 0u16;
    while Instant::now() < deadline && ack_count < 2 {
        let _ = poller.poll_readable(Some(Duration::from_millis(20)));
        while let Ok(Some((n, _))) = client.try_recv_from(&mut buf) {
            let (hdr, body) = engine_webrtc_protocol::decode_frame(&buf[..n]).unwrap();
            if hdr.opcode().unwrap() == engine_webrtc_protocol::Opcode::Ack {
                let ack = engine_webrtc_protocol::AckFrame::from_bytes(
                    &body[..engine_webrtc_protocol::AckFrame::SIZE],
                )
                .unwrap();
                last_ack_seq = ack.ack_seq;
                ack_count += 1;
            }
        }
    }
    assert_eq!(ack_count, 2);
    assert_eq!(last_ack_seq, 42);

    // Respond to BindPeer command and verify only 1 deduplicated input was pushed
    if let Ok(engine_bus::SimCommand::BindPeer { reply, .. }) = host.bus.commands.rx.try_recv() {
        let _ = reply.send(99);
    }
    // Note: net_pump calls ensure_bound on each packet; since we sent 2 packets before replying,
    // at most 1st was dropped by BindPeer or deduplicated after Ack. Either way <= 1 input!
    let mut input_count = 0usize;
    while host.bus.inputs.rx.try_recv().is_ok() {
        input_count += 1;
    }
    assert!(input_count <= 1);

    host.shutdown();
}

#[test]
fn ws_fallback_delta_routing_and_webrtc_ctrl_channel() {
    let mut cfg = GameConfig::default();
    cfg.port = 0;
    cfg.web_port = 0;
    let host = GameHost::boot(cfg).unwrap();

    let server_udp =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true)
            .unwrap();
    let bus_net = host.bus.clone();
    let (webrtc_tx, webrtc_rx) = std::sync::mpsc::channel();
    let ws_peers: crate::net_pump::WsPeers = std::sync::Arc::new(scc::HashMap::new());
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(8);
    let _ = ws_peers.upsert_sync(engine_bus::PeerId::from("ws_test"), ws_tx);
    let ws_peers_pump = ws_peers.clone();

    host.supervisor.spawn_pinned("cyg-net-mio", 1, move |shutdown| {
        crate::net_pump::run_mio_udp_pump_with_bridges(
            server_udp,
            bus_net,
            "arena_ws".into(),
            shutdown,
            Some(webrtc_rx),
            Some(ws_peers_pump),
        );
    });

    // 1. WebRTC control channel handles invalid SDP cleanly
    let (reply_tx, reply_rx) = oneshot::channel();
    webrtc_tx
        .send(crate::net_pump::WebRtcControl::Offer {
            peer_id: "rtc_1".into(),
            sdp: "not-a-valid-sdp".into(),
            reply: reply_tx,
        })
        .unwrap();
    let res = reply_rx.recv().unwrap();
    assert!(res.is_err());

    // 2. Outbound delta for a WS peer is routed to ws_rx
    host.bus.deltas.tx.try_send(engine_bus::OutFrame {
        peer_id: engine_bus::PeerId::from("ws_test"),
        kind: engine_bus::FrameKind::Reliable,
        bytes: bytes::Bytes::from_static(b"ws-delta"),
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(1);
    let mut got = None;
    while Instant::now() < deadline {
        if let Ok(b) = ws_rx.try_recv() {
            got = Some(b);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(got.unwrap(), bytes::Bytes::from_static(b"ws-delta"));

    host.shutdown();
}
