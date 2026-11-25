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
        (module
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (memory (export "memory") 1)
          (data (i32.const 0) "\aa\bb\cc\dd")
          (func (export "on_tick") (param i32 f32)
            (call $bcast (i32.const 0) (i32.const 0) (i32.const 4))
          )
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

    let deadline = Instant::now() + Duration::from_millis(200);
    while host.telemetry.summary().count == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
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
        (module
          (import "env" "host_broadcast" (func $bcast (param i32 i32 i32)))
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32)
            (i32.const 1024)
          )
          (func (export "on_input") (param $pid i32) (param $ptr i32) (param $len i32)
            (call $bcast (i32.const 0) (local.get $ptr) (local.get $len))
          )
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

    host.supervisor
        .spawn_pinned("cyg-net-mio", 1, move |shutdown| {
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
    assert_eq!(classify_packet(&raw), PacketKind::Udp);

    // 2. STUN Binding Request (first byte 0x00, magic cookie 0x2112A442 at [4..8])
    let mut stun = [0u8; 20];
    stun[1] = 0x01;
    stun[4..8].copy_from_slice(&[0x21, 0x12, 0xA4, 0x42]);
    assert_eq!(classify_packet(&stun), PacketKind::WebRtc);

    // 3. DTLS packet (first byte in 20..=63)
    assert_eq!(
        classify_packet(&[22u8, 0xfe, 0xff, 0x00]),
        PacketKind::WebRtc
    );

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

    host.supervisor
        .spawn_pinned("cyg-net-mio", 1, move |shutdown| {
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
    host.start_simulation(None);

    let server_udp =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true)
            .unwrap();
    let ws_listener =
        engine_net::MioWsListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let ws_addr = ws_listener.local_addr();
    let bus_net = host.bus.clone();
    let rooms_net = host.rooms.clone();
    let (webrtc_tx, webrtc_rx) = std::sync::mpsc::channel();

    host.supervisor
        .spawn_pinned("cyg-net-mio", 1, move |shutdown| {
            crate::net::run_mio_udp_pump_with_bridges(
                server_udp,
                bus_net,
                "relay".into(),
                shutdown,
                Some(webrtc_rx),
                Some(ws_listener),
                Some(rooms_net),
            );
        });

    // 1. WebRTC control channel handles invalid SDP cleanly
    let (reply_tx, reply_rx) = oneshot::channel();
    webrtc_tx
        .send(crate::net::WebRtcControl::Offer {
            peer_id: "rtc_1".into(),
            sdp: "not-a-valid-sdp".into(),
            reply: reply_tx,
        })
        .unwrap();
    let res = reply_rx.recv().unwrap();
    assert!(res.is_err());

    // 2. Live mio WebSocket client connects to /ws/relay and relays frames through cyg-net-mio
    let url = format!("ws://{ws_addr}/ws/relay");
    let (mut ws_a, _) = tungstenite::connect(&url).expect("ws_a connect");
    let (mut ws_b, _) = tungstenite::connect(&url).expect("ws_b connect");
    if let tungstenite::stream::MaybeTlsStream::Plain(s) = ws_b.get_mut() {
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    }

    let mut scratch = bytes::BytesMut::new();
    let pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        0,
        1,
        0,
        b"hi-ws",
        &mut scratch,
    );
    ws_a.send(tungstenite::Message::Binary(pkt.to_vec().into()))
        .expect("ws_a send");

    let mut got_relay = false;
    for _ in 0..10 {
        if let Ok(tungstenite::Message::Binary(bytes)) = ws_b.read()
            && bytes.starts_with(b"hi-ws")
        {
            got_relay = true;
            break;
        }
    }
    assert!(got_relay, "expected ws_b to receive relayed mio WebSocket frame");

    host.shutdown();
}

#[test]
fn builtin_relay_queue_and_lobby_rooms_work_without_wasm() {
    let mut cfg = GameConfig::default();
    cfg.port = 0;
    cfg.web_port = 0;
    let host = GameHost::boot(cfg).unwrap();
    host.start_simulation(None); // No WASM loaded!

    // 1. Join "queue" with 2 peers -> emits "match_ready" to both
    let (r1, rx1) = oneshot::channel();
    let (r2, rx2) = oneshot::channel();
    host.bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: "q1".into(),
            room: "queue".into(),
            reply: r1,
        })
        .unwrap();
    host.bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: "q2".into(),
            room: "queue".into(),
            reply: r2,
        })
        .unwrap();
    assert!(rx1.recv().unwrap() > 0);
    assert!(rx2.recv().unwrap() > 0);

    let deadline = Instant::now() + Duration::from_secs(1);
    let mut matched = Vec::new();
    while Instant::now() < deadline && matched.len() < 2 {
        if let Ok(frame) = host.bus.deltas.rx.try_recv() {
            matched.push(frame);
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(matched.len(), 2);
    assert!(
        matched
            .iter()
            .all(|f| f.kind == engine_bus::FrameKind::Reliable)
    );

    // 2. Join "lobby" -> receives room count snapshot
    let (r3, rx3) = oneshot::channel();
    host.bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: "l1".into(),
            room: "lobby".into(),
            reply: r3,
        })
        .unwrap();
    assert!(rx3.recv().unwrap() > 0);

    let lobby_snap = host
        .bus
        .deltas
        .rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert_eq!(lobby_snap.peer_id, "l1");
    assert_eq!(lobby_snap.bytes[0], 0x01); // TAG_STATE

    host.shutdown();
}

#[test]
fn live_mio_udp_roundtrip_with_colyseus_assemblyscript_room() {
    let sdk_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/server/assemblyscript");
    let out_wasm = std::env::temp_dir().join("cyg_as_server_live_test.wasm");
    let status = match std::process::Command::new("asc")
        .current_dir(&sdk_dir)
        .args([
            "example.ts",
            "--outFile",
            out_wasm.to_str().unwrap(),
            "--runtime",
            "stub",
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
    cfg.tick_rate = 100;
    let host = GameHost::boot(cfg).unwrap();
    host.wasm
        .compile_and_cache("as_arena", &wasm_bytes)
        .unwrap();
    host.start_simulation(Some("as_arena".into()));

    let server_udp =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, true)
            .unwrap();
    let server_addr = server_udp.local_addr();
    let bus_net = host.bus.clone();
    host.supervisor
        .spawn_pinned("cyg-net-mio", 1, move |shutdown| {
            run_mio_udp_pump(server_udp, bus_net, "as_arena_live".into(), shutdown);
        });

    let mut client =
        engine_net::MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 65536, 65536, false)
            .unwrap();
    let mut poller = engine_net::MioPoller::new(16).unwrap();
    poller.register_udp(&mut client).unwrap();

    let mut msg = vec![0x02, 4, 0, b'm', b'o', b'v', b'e'];
    msg.extend_from_slice(&12.5f32.to_le_bytes());
    msg.extend_from_slice(&24.0f32.to_le_bytes());

    let mut scratch = bytes::BytesMut::new();
    let pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        0,
        1,
        0,
        &msg,
        &mut scratch,
    );
    client.try_send_to(server_addr, &pkt).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut buf = vec![0u8; engine_webrtc_protocol::MAX_FRAME];
    let mut saw_chat = false;
    let mut saw_state = false;
    while Instant::now() < deadline && !(saw_chat && saw_state) {
        let _ = poller.poll_readable(Some(Duration::from_millis(20)));
        while let Ok(Some((n, _))) = client.try_recv_from(&mut buf) {
            let (hdr, body) = engine_webrtc_protocol::decode_frame(&buf[..n]).unwrap();
            if hdr.opcode().unwrap() == engine_webrtc_protocol::Opcode::Delta && !body.is_empty() {
                if body
                    == [
                        0x02, 4, 0, b'c', b'h', b'a', b't', b'1', b' ', b'j', b'o', b'i', b'n',
                        b'e', b'd', b'.',
                    ]
                {
                    saw_chat = true;
                } else if body[0] == 0x01 {
                    saw_state = true;
                }
            }
        }
    }
    assert!(
        saw_chat,
        "expected AssemblyScript room join chat broadcast over UDP"
    );
    assert!(
        saw_state,
        "expected AssemblyScript room entity state delta over UDP"
    );

    host.shutdown();
}
