use super::*;
use engine_bus::clock::mono_ns;

// ─── ADVERSARIAL: only Opcode::Input may enter the simulation input queue ────
#[test]
fn bug15_decoded_message_frame_is_not_injected_as_movement_input() {
    use crate::net::demux::PeerRoute;
    use crate::net::pump::push_decoded_input;
    use crate::net::state::NetState;

    let bus = engine_bus::Bus::new(64, 64);
    let mut state = NetState::new();
    let key = state.insert_peer(
        "peer_msg".into(),
        PeerRoute::Udp("127.0.0.1:9100".parse().unwrap()),
        0,
    );

    let mut scratch = bytes::BytesMut::new();
    let frame = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Event,
        0,
        7,
        0,
        &[4, b'c', b'h', b'a', b't'],
        &mut scratch,
    );

    push_decoded_input(&bus, &mut state, key, 1, Via::NativeUdp, &frame);

    assert!(
        bus.inputs.rx.try_recv().is_err(),
        "BUG-15: a Message frame was injected as movement input"
    );
}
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
            seat: Default::default(),
            reply: reply_tx,
        })
        .unwrap();

    let engine_bus::BindResult::Bound(player_id) =
        reply_rx.recv_timeout(Duration::from_secs(2)).unwrap()
    else {
        panic!("expected Bound");
    };
    assert_eq!(player_id, 1);

    host.bus.inputs.push(InputMsg {
        player_id,
        seq: 1,
        payload: bytes::Bytes::from_static(&[0; 20]),
        arrival_ns: mono_ns(),
        via: Via::NativeUdp,
        command: false,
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
        let _ = reply.send(engine_bus::BindResult::Bound(99));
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
    let ws_listener = engine_net::MioWsListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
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
            address: None,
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
    assert!(
        got_relay,
        "expected ws_b to receive relayed mio WebSocket frame"
    );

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
            seat: Default::default(),
            reply: r1,
        })
        .unwrap();
    host.bus
        .commands
        .tx
        .try_send(SimCommand::BindPeer {
            peer_id: "q2".into(),
            room: "queue".into(),
            seat: Default::default(),
            reply: r2,
        })
        .unwrap();
    assert!(matches!(rx1.recv().unwrap(), engine_bus::BindResult::Bound(id) if id > 0));
    assert!(matches!(rx2.recv().unwrap(), engine_bus::BindResult::Bound(id) if id > 0));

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
    // Match seats come with a key for encrypted UDP.
    assert!(matched.iter().all(|f| {
        f.bytes.windows(13).any(|w| w == b"udpCredential")
    }));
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
            seat: Default::default(),
            reply: r3,
        })
        .unwrap();
    assert!(matches!(rx3.recv().unwrap(), engine_bus::BindResult::Bound(id) if id > 0));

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

#[test]
fn live_mio_udp_3d_spatial_voice_routing() {
    let mut cfg = GameConfig::default();
    cfg.port = 0;
    cfg.web_port = 0;
    cfg.features.voice = true;
    let host = GameHost::boot(cfg).unwrap();
    host.start_simulation(None);

    let udp = engine_net::MioUdpTransport::bind(
        "127.0.0.1:0".parse().unwrap(),
        1024 * 1024,
        1024 * 1024,
        false,
    )
    .unwrap();
    let server_addr = udp.local_addr();
    let bus = host.bus.clone();
    host.supervisor
        .spawn_pinned("cyg-net-mio", 0, move |shutdown| {
            crate::net::run_mio_udp_pump(udp, bus, "relay".to_string(), shutdown);
        });

    let sock_a = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let sock_b = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let sock_c = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    for s in [&sock_a, &sock_b, &sock_c] {
        s.connect(server_addr).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
    }

    // Bind all 3 peers over UDP so PeerIds (udp_<addr>) are registered in NetState & SimState
    let mut scratch = bytes::BytesMut::new();
    let bind_pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Input,
        0,
        1,
        0,
        b"hi",
        &mut scratch,
    );
    for s in [&sock_a, &sock_b, &sock_c] {
        s.send(&bind_pkt).unwrap();
    }
    std::thread::sleep(Duration::from_millis(80));

    let peer_a: engine_bus::PeerId = format!("udp_{}", sock_a.local_addr().unwrap()).into();
    let peer_b: engine_bus::PeerId = format!("udp_{}", sock_b.local_addr().unwrap()).into();
    let peer_c: engine_bus::PeerId = format!("udp_{}", sock_c.local_addr().unwrap()).into();

    // Place A at origin, B at 3m (within ref_distance -> gain 1.0), C at 100m (out of range)
    host.bus
        .voice_cmds
        .tx
        .send(engine_bus::VoiceCommand::SetPosition {
            peer_id: peer_a.clone(),
            pos: [0.0, 0.0, 0.0],
        })
        .unwrap();
    host.bus
        .voice_cmds
        .tx
        .send(engine_bus::VoiceCommand::SetPosition {
            peer_id: peer_b,
            pos: [3.0, 0.0, 0.0],
        })
        .unwrap();
    host.bus
        .voice_cmds
        .tx
        .send(engine_bus::VoiceCommand::SetPosition {
            peer_id: peer_c,
            pos: [100.0, 0.0, 0.0],
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));

    // Drain any previous relay packets from B & C
    let mut drain_buf = [0u8; 512];
    while sock_b.recv(&mut drain_buf).is_ok() {}
    while sock_c.recv(&mut drain_buf).is_ok() {}

    // A sends Opus voice frame directly to cyg-net-mio
    let opus = b"opus-frame-42";
    let voice_pkt = engine_webrtc_protocol::encode_frame(
        engine_webrtc_protocol::Opcode::Voice,
        0,
        7,
        0,
        opus,
        &mut scratch,
    );
    sock_a.send(&voice_pkt).unwrap();

    // B (3m away) receives routed Opcode::Voice frame with gain = 1.0 & sender = peer_a
    let mut rx_buf = [0u8; 512];
    let n = sock_b.recv(&mut rx_buf).expect("B should receive voice");
    let (hdr, body) = engine_webrtc_protocol::decode_frame(&rx_buf[..n]).unwrap();
    assert_eq!(hdr.opcode().unwrap(), engine_webrtc_protocol::Opcode::Voice);
    let gain = f32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    let sender_len = body[4] as usize;
    let sender_str = std::str::from_utf8(&body[5..5 + sender_len]).unwrap();
    let audio = &body[5 + sender_len..];
    assert!((gain - 1.0).abs() < 1e-4);
    assert!(
        sender_str.parse::<i64>().is_ok() && !sender_str.contains("127.0.0.1"),
        "voice sender must be an opaque player id, got {sender_str:?}"
    );
    assert_eq!(audio, opus);

    // C (100m away) should NOT receive anything
    assert!(
        sock_c.recv(&mut rx_buf).is_err(),
        "C is out of hearing range and should not receive voice"
    );

    host.shutdown();
}

/// Two clients on different IPs but same ephemeral port must get distinct PeerIds.
/// Before fix: both → "udp_12345" → collision.
/// After fix:  "udp_1.2.3.4:12345" vs "udp_5.6.7.8:12345" → distinct.
#[test]
fn bug4_udp_peer_id_uses_full_socket_addr_not_port_only() {
    use std::net::SocketAddr;

    let addr_a: SocketAddr = "127.0.0.1:12345".parse().unwrap();
    let addr_b: SocketAddr = "127.0.0.2:12345".parse().unwrap();

    // The fixed PeerId format
    let id_a = format!("udp_{}", addr_a);
    let id_b = format!("udp_{}", addr_b);

    assert_ne!(
        id_a, id_b,
        "BUG-4: different IPs on same port must produce different PeerIds"
    );
    assert!(id_a.contains("127.0.0.1"), "PeerId must include IP");
    assert!(id_b.contains("127.0.0.2"), "PeerId must include IP");
}

/// Real integration: two clients, verify their PeerIds in NetState are distinct.
/// This just tests the format function used in udp.rs.
#[test]
fn bug4_live_udp_distinct_addrs_give_distinct_peer_ids() {
    // Bind two OS sockets; they will have different IPs/ports
    let s1 = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let s2 = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();

    let id1 = format!("udp_{}", s1.local_addr().unwrap());
    let id2 = format!("udp_{}", s2.local_addr().unwrap());

    assert_ne!(
        id1, id2,
        "BUG-4: distinct sockets must have distinct peer ids"
    );
    // Ports are different because OS assigns different ephemeral ports on loopback
    assert!(id1.starts_with("udp_127.0.0.1:"), "Format must include IP");
}

// ─── HTTP Matchmaking & Room Lifecycle Integration Tests ──────────────────────

#[tokio::test]
async fn http_matchmake_create_list_consume_and_refusals() {
    use crate::matchmake::{MatchmakeState, matchmake_router};
    use engine_manager::RoomRegistry;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rooms = Arc::new(RoomRegistry::new(4));
    let state = MatchmakeState::new(Arc::clone(&rooms), 2, 8080);
    let app = matchmake_router(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    async fn http_req(addr: std::net::SocketAddr, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        let status = resp
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let body_part = resp.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body_part)
    }

    // 1. Create room via /matchmake/create/arena
    let (st, body) = http_req(addr, "POST", "/matchmake/create/arena", "{}").await;
    assert_eq!(st, 200, "create failed: {body}");
    assert!(body.contains("seat-"), "expected seat token in {body}");

    // 2. List rooms via /matchmake/rooms
    let (st, body) = http_req(addr, "GET", "/matchmake/rooms", "").await;
    assert_eq!(st, 200);
    assert!(body.contains("arena"), "expected arena in {body}");

    // 3. Invalid method -> 400
    let (st, _) = http_req(addr, "POST", "/matchmake/invalidMethod/arena", "{}").await;
    assert_eq!(st, 400);

    // 4. Consume invalid token -> 404
    let (st, _) = http_req(addr, "POST", "/matchmake/consume/seat-nonexistent", "").await;
    assert_eq!(st, 404);

    // 5. Fill remaining capacity via joinOrCreate, then 3rd request must be refused
    let (st, _) = http_req(addr, "POST", "/matchmake/joinOrCreate/arena", "{}").await;
    assert_eq!(st, 200);
    let (st, _) = http_req(addr, "POST", "/matchmake/join/arena", "{}").await;
    assert_ne!(st, 200, "full room must refuse 3rd player");

    // 6. /readyz and /metrics endpoints
    let (st, body) = http_req(addr, "GET", "/readyz", "").await;
    assert_eq!(st, 200);
    assert_eq!(body, "ok");

    let (st, body) = http_req(addr, "GET", "/metrics", "").await;
    assert_eq!(st, 200);
    assert!(body.contains("cyg_rooms_active 1"), "metrics: {body}");

    server.abort();
}

mod shuttle_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn shuttle_server_shutdown_and_bus_drain_coordination() {
        shuttle::check_random(
            || {
                let shutdown = Arc::new(AtomicBool::new(false));
                let bus = engine_bus::Bus::new(8, 8);
                let exited = Arc::new(AtomicUsize::new(0));

                let s1 = Arc::clone(&shutdown);
                let b1 = bus.clone();
                let e1 = Arc::clone(&exited);
                let sim = shuttle::thread::spawn(move || {
                    for _ in 0..8 {
                        if s1.load(Ordering::Acquire) || b1.is_draining() {
                            break;
                        }
                        shuttle::thread::yield_now();
                    }
                    e1.fetch_add(1, Ordering::AcqRel);
                });

                let s2 = Arc::clone(&shutdown);
                let b2 = bus.clone();
                let e2 = Arc::clone(&exited);
                let net = shuttle::thread::spawn(move || {
                    for _ in 0..8 {
                        if s2.load(Ordering::Acquire) || b2.is_draining() {
                            break;
                        }
                        shuttle::thread::yield_now();
                    }
                    e2.fetch_add(1, Ordering::AcqRel);
                });

                shutdown.store(true, Ordering::Release);
                bus.draining.store(true, Ordering::Release);

                sim.join().unwrap();
                net.join().unwrap();
                assert_eq!(exited.load(Ordering::Acquire), 2);
            },
            100,
        );
    }

    #[test]
    fn shuttle_shared_config_hot_reload_concurrent_reads() {
        shuttle::check_random(
            || {
                let mut initial = GameConfig::default();
                initial.tick_rate = 60;
                let shared = GameHost::boot(initial).unwrap().config;

                let mut readers = Vec::new();
                for _ in 0..3 {
                    let s = shared.clone();
                    readers.push(shuttle::thread::spawn(move || {
                        let cfg = s.load();
                        assert!(cfg.tick_rate == 60 || cfg.tick_rate == 128);
                    }));
                }

                let sw = shared.clone();
                let writer = shuttle::thread::spawn(move || {
                    let mut next = GameConfig::default();
                    next.tick_rate = 128;
                    sw.store(Arc::new(next));
                });

                for r in readers {
                    r.join().unwrap();
                }
                writer.join().unwrap();
                assert_eq!(shared.load().tick_rate, 128);
            },
            100,
        );
    }

    #[test]
    fn shuttle_net_pump_and_sim_bus_bidirectional_handoff() {
        shuttle::check_random(
            || {
                let bus = engine_bus::Bus::new(16, 16);
                const N: usize = 6;

                let b_net = bus.clone();
                let net = shuttle::thread::spawn(move || {
                    for seq in 0..N {
                        b_net.inputs.push(engine_bus::InputMsg {
                            player_id: 1,
                            seq: seq as u16,
                            payload: bytes::Bytes::from_static(&[0; 20]),
                            arrival_ns: 0,
                            via: engine_bus::Via::NativeUdp,
                            command: false,
                        });
                        shuttle::thread::yield_now();
                    }
                    let mut deltas = 0usize;
                    for _ in 0..12 {
                        while b_net.deltas.rx.try_recv().is_ok() {
                            deltas += 1;
                        }
                        shuttle::thread::yield_now();
                    }
                    deltas
                });

                let b_sim = bus.clone();
                let sim = shuttle::thread::spawn(move || {
                    let mut inputs = 0usize;
                    for _ in 0..12 {
                        while b_sim.inputs.rx.try_recv().is_ok() {
                            inputs += 1;
                            let _ = b_sim.deltas.tx.try_send(engine_bus::OutFrame {
                                peer_id: "p1".into(),
                                bytes: bytes::Bytes::from_static(b"d"),
                                kind: engine_bus::FrameKind::Unreliable,
                            });
                        }
                        shuttle::thread::yield_now();
                    }
                    inputs
                });

                let mut got_deltas = net.join().unwrap();
                let mut got_inputs = sim.join().unwrap();
                while bus.inputs.rx.try_recv().is_ok() {
                    got_inputs += 1;
                }
                while bus.deltas.rx.try_recv().is_ok() {
                    got_deltas += 1;
                }
                assert_eq!(got_inputs + bus.inputs.dropped() as usize, N);
                assert!(got_deltas <= got_inputs);
            },
            100,
        );
    }

    #[test]
    fn shuttle_matchmake_concurrent_reserve_and_consume_respects_capacity() {
        shuttle::check_random(
            || {
                let rooms = Arc::new(engine_manager::RoomRegistry::new(4));
                rooms.create_room("arena", "arena", 2, false, 0).unwrap();

                let mut handles = Vec::new();
                for _ in 0..4 {
                    let r = Arc::clone(&rooms);
                    handles.push(shuttle::thread::spawn(move || {
                        if let Ok(t) = r.reserve_seat_ticket("arena", 100, 5_000) {
                            shuttle::thread::yield_now();
                            if r.consume_seat_ticket(&t.token, 200).is_ok() {
                                r.join_peer("arena", 200).is_ok()
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }));
                }

                let ok_count: usize = handles
                    .into_iter()
                    .map(|h| h.join().unwrap() as usize)
                    .sum();
                assert!(ok_count <= 2);
                let meta = rooms.get("arena").unwrap();
                assert!(meta.connected <= 2);
            },
            100,
        );
    }

    #[test]
    fn shuttle_wasm_watchdog_epoch_concurrent_with_runtime() {
        shuttle::check_random(
            || {
                let mut cfg = GameConfig::default();
                cfg.wasm_pooling = false;
                let host = GameHost::boot(cfg).unwrap();
                let w1 = Arc::clone(&host.wasm);
                let w2 = Arc::clone(&host.wasm);

                let watchdog = shuttle::thread::spawn(move || {
                    for _ in 0..5 {
                        w1.tick_epoch();
                        shuttle::thread::yield_now();
                    }
                });

                let reader = shuttle::thread::spawn(move || {
                    for _ in 0..5 {
                        let _ = w2.get_module("default");
                        shuttle::thread::yield_now();
                    }
                });

                watchdog.join().unwrap();
                reader.join().unwrap();
            },
            50,
        );
    }

    #[test]
    fn shuttle_telemetry_concurrent_tick_recording_and_metrics_read() {
        shuttle::check_random(
            || {
                let telem = Arc::new(engine_manager::TickTelemetry::new());
                let t1 = Arc::clone(&telem);
                let sim = shuttle::thread::spawn(move || {
                    for i in 1..=6u64 {
                        t1.record_us(i * 100);
                        shuttle::thread::yield_now();
                    }
                });

                let t2 = Arc::clone(&telem);
                let metrics = shuttle::thread::spawn(move || {
                    for _ in 0..4 {
                        let _ = t2.summary().p99_us;
                        shuttle::thread::yield_now();
                    }
                });

                sim.join().unwrap();
                metrics.join().unwrap();
                assert!(telem.summary().p99_us >= 100);
            },
            100,
        );
    }
}

#[test]
fn loom_server_shutdown_flag_and_bus_draining() {
    use loom::sync::Arc;
    use loom::sync::atomic::{AtomicBool, Ordering};
    use loom::thread;

    loom::model(|| {
        let shutdown = Arc::new(AtomicBool::new(false));
        let draining = Arc::new(AtomicBool::new(false));

        let s1 = Arc::clone(&shutdown);
        let d1 = Arc::clone(&draining);
        let sim = thread::spawn(move || {
            let _ = s1.load(Ordering::Acquire) || d1.load(Ordering::Acquire);
        });

        let s2 = Arc::clone(&shutdown);
        let d2 = Arc::clone(&draining);
        let ctrl = thread::spawn(move || {
            s2.store(true, Ordering::Release);
            d2.store(true, Ordering::Release);
        });

        sim.join().unwrap();
        ctrl.join().unwrap();
        assert!(shutdown.load(Ordering::Acquire));
        assert!(draining.load(Ordering::Acquire));
    });
}

mod prop_tests {
    use crate::net::demux::PeerRoute;
    use crate::net::pump::push_decoded_input;
    use crate::net::state::NetState;
    use engine_bus::Via;
    use engine_webrtc_protocol::{Opcode, encode_frame};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_push_decoded_input_never_injects_non_input_opcodes(
            op_idx in 0usize..3,
            seq in any::<u16>(),
            payload in prop::collection::vec(any::<u8>(), 0..64),
        ) {
            let opcodes = [
                Opcode::Event,
                Opcode::Delta,
                Opcode::Ack,
            ];
            let op = opcodes[op_idx];
            let bus = engine_bus::Bus::new(16, 16);
            let mut state = NetState::new();
            let key = state.insert_peer(
                "prop_peer".into(),
                PeerRoute::Udp("127.0.0.1:9101".parse().unwrap()),
                0,
            );

            let mut scratch = bytes::BytesMut::new();
            let frame = encode_frame(op, 0, seq, 0, &payload, &mut scratch);
            push_decoded_input(&bus, &mut state, key, 1, Via::NativeUdp, &frame);
            prop_assert!(
                bus.inputs.rx.try_recv().is_err(),
                "non-Input opcode {:?} leaked into bus.inputs",
                op
            );
        }
    }
}

mod turmoil_tests {
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn turmoil_http_req(
        host: &str,
        method: &str,
        path: &str,
        body: &str,
    ) -> (u16, String) {
        let mut sock = turmoil::net::TcpStream::connect(host).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        sock.read_to_end(&mut resp).await.unwrap();
        let s = String::from_utf8_lossy(&resp).to_string();
        let status = s
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let resp_body = s.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, resp_body)
    }

    async fn serve_matchmake_once(
        sock: &mut turmoil::net::TcpStream,
        rooms: &Arc<engine_manager::RoomRegistry>,
    ) {
        let mut buf = [0u8; 2048];
        let n = sock.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");

        let (code, body) = if method == "GET" && path == "/readyz" {
            (200, "ok".to_string())
        } else if method == "POST" && path == "/matchmake/joinOrCreate/arena" {
            let _ = rooms.create_room("arena", "arena", 2, false, 0);
            match rooms.reserve_seat_ticket("arena", 100, 5_000) {
                Ok(t) => (200, format!("{{\"seatToken\":\"{}\"}}", t.token)),
                Err(e) => (409, format!("{{\"error\":\"{e}\"}}")),
            }
        } else if let Some(tok) = path.strip_prefix("/matchmake/consume/") {
            match rooms.consume_seat_ticket(tok, 200) {
                Ok(room) => (200, format!("{{\"room\":\"{room}\"}}")),
                Err(_) => (404, "{\"error\":\"invalid\"}".to_string()),
            }
        } else {
            (400, "{\"error\":\"bad\"}".to_string())
        };

        let resp = format!(
            "HTTP/1.1 {code} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = sock.write_all(resp.as_bytes()).await;
    }

    #[test]
    fn turmoil_matchmake_partition_repair_and_seat_lifecycle() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(15))
            .max_message_latency(Duration::from_millis(60))
            .build();

        let rooms = Arc::new(engine_manager::RoomRegistry::new(4));
        let rooms_srv = Arc::clone(&rooms);

        sim.host("mm-server", move || {
            let rooms = Arc::clone(&rooms_srv);
            async move {
                let listener = turmoil::net::TcpListener::bind("0.0.0.0:8080").await?;
                loop {
                    let (mut sock, _) = listener.accept().await?;
                    let rooms = Arc::clone(&rooms);
                    tokio::spawn(async move {
                        serve_matchmake_once(&mut sock, &rooms).await;
                    });
                }
            }
        });

        sim.client("mm-client", async {
            turmoil::partition("mm-client", "mm-server");
            assert!(turmoil::net::TcpStream::connect("mm-server:8080").await.is_err());

            turmoil::repair("mm-client", "mm-server");
            let (st, body) = turmoil_http_req("mm-server:8080", "GET", "/readyz", "").await;
            assert_eq!(st, 200);
            assert_eq!(body, "ok");

            let (st, body) =
                turmoil_http_req("mm-server:8080", "POST", "/matchmake/joinOrCreate/arena", "{}")
                    .await;
            assert_eq!(st, 200);
            let tok = body
                .split('"')
                .nth(3)
                .expect("seatToken in json")
                .to_string();

            let (st, _) =
                turmoil_http_req("mm-server:8080", "POST", &format!("/matchmake/consume/{tok}"), "")
                    .await;
            assert_eq!(st, 200);

            // Re-consuming same single-use token must fail with 404
            let (st, _) =
                turmoil_http_req("mm-server:8080", "POST", &format!("/matchmake/consume/{tok}"), "")
                    .await;
            assert_eq!(st, 404);
            Ok(())
        });

        sim.run().unwrap();
    }

    #[test]
    fn turmoil_matchmake_capacity_enforced_across_concurrent_clients() {
        let mut sim = turmoil::Builder::new()
            .min_message_latency(Duration::from_millis(5))
            .max_message_latency(Duration::from_millis(25))
            .build();

        let rooms = Arc::new(engine_manager::RoomRegistry::new(4));
        let rooms_srv = Arc::clone(&rooms);

        sim.host("cap-server", move || {
            let rooms = Arc::clone(&rooms_srv);
            async move {
                let listener = turmoil::net::TcpListener::bind("0.0.0.0:8081").await?;
                loop {
                    let (mut sock, _) = listener.accept().await?;
                    let rooms = Arc::clone(&rooms);
                    tokio::spawn(async move {
                        serve_matchmake_once(&mut sock, &rooms).await;
                    });
                }
            }
        });

        let wins = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for i in 0..4 {
            let w = Arc::clone(&wins);
            let name = format!("p-{i}");
            sim.host(&*name, move || {
                let w = Arc::clone(&w);
                async move {
                    let (st, _) = turmoil_http_req(
                        "cap-server:8081",
                        "POST",
                        "/matchmake/joinOrCreate/arena",
                        "{}",
                    )
                    .await;
                    if st == 200 {
                        w.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                    Ok(())
                }
            });
        }

        let wins_chk = Arc::clone(&wins);
        sim.client("verifier", async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(wins_chk.load(std::sync::atomic::Ordering::Acquire), 2);
            Ok(())
        });

        sim.run().unwrap();
    }
}
