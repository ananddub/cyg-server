//! A signaling socket may only speak for itself, inside its own room.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use engine_config::LimitsConfig;

use crate::{ClientAddr, SignalError, SignalHub, SignalMsg, signaling_router};

/// Open a signaling WebSocket by hand and return the stream after the upgrade.
async fn connect(addr: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    assert!(head.starts_with(b"HTTP/1.1 101"));
    stream
}

/// Send one masked text frame (all-zero mask).
async fn send(stream: &mut TcpStream, msg: &SignalMsg) {
    let text = serde_json::to_string(msg).unwrap();
    let mut frame = vec![0x81];
    assert!(text.len() < 126);
    frame.push(0x80 | text.len() as u8);
    frame.extend_from_slice(&[0; 4]);
    frame.extend_from_slice(text.as_bytes());
    stream.write_all(&frame).await.unwrap();
}

fn offer(from: &str, to: &str) -> SignalMsg {
    SignalMsg::Offer {
        from: from.into(),
        to: to.into(),
        sdp: "v".into(),
    }
}

#[tokio::test]
async fn sender_identity_is_tied_to_the_socket() {
    let hub = Arc::new(SignalHub::new());
    let mut server = hub.attach_server_sink();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = signaling_router(hub.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let _victim = connect(addr, "/ws/room/victim").await;
    let mut attacker = connect(addr, "/ws/room/attacker").await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    send(&mut attacker, &offer("victim", "server")).await;
    send(&mut attacker, &offer("attacker", "server")).await;

    let first = tokio::time::timeout(Duration::from_secs(2), server.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first, offer("attacker", "server"), "spoofed offer forwarded");
}

#[tokio::test]
async fn reserved_and_oversized_identifiers_are_refused() {
    let hub = SignalHub::new();
    assert!(hub.register("server".into(), "r".into(), 8).await.is_err());
    assert!(
        hub.register("x".repeat(200).into(), "r".into(), 8)
            .await
            .is_err()
    );
    let _rx = hub.register("a".into(), "r".into(), 8).await.unwrap();
    assert!(hub.may_signal("r", "a").await);
    assert!(hub.may_signal("r", "server").await);
    assert!(!hub.may_signal("elsewhere", "a").await);
}

#[tokio::test]
async fn one_address_holds_only_its_share_of_signaling_sockets() {
    let hub = SignalHub::new();
    hub.set_limits(LimitsConfig {
        connections_per_ip: 2,
        ..LimitsConfig::default()
    });
    let here: std::net::IpAddr = "203.0.113.7".parse().unwrap();
    let there: std::net::IpAddr = "203.0.113.8".parse().unwrap();
    let join = async |id: &str, from| hub.register_from(id.into(), "r".into(), 8, Some(from)).await;
    let _a = join("a", here).await.unwrap();
    // A refused registration takes no place.
    assert!(join("a", here).await.is_err());
    let _b = join("b", here).await.unwrap();
    assert_eq!(join("c", here).await.unwrap_err(), SignalError::TooManyFromAddress);
    assert!(!hub.room_peers("r").await.iter().any(|id| id == "c"));
    let _d = join("d", there).await.unwrap();
    assert_eq!(hub.address_of("d").await, Some(there));

    hub.unregister("a", "r").await;
    assert_eq!(hub.address_of("a").await, None);
    let _c = join("c", here).await.unwrap();
}

#[tokio::test]
async fn the_router_tells_the_hub_where_sockets_come_from() {
    let hub = Arc::new(SignalHub::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = signaling_router(hub.clone()).into_make_service_with_connect_info::<ClientAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let _socket = connect(addr, "/ws/room/peer").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(hub.address_of("peer").await, Some(addr.ip()));
}

#[tokio::test]
async fn credentials_zero_limit_and_partial_slot_release() {
    let hub = SignalHub::new();
    assert!(hub.admits("any", None));

    hub.require_credentials(Arc::new(|room, token| {
        room == "vip" && token == Some("secret-1")
    }));
    assert!(hub.admits("vip", Some("secret-1")));
    assert!(!hub.admits("vip", None));
    assert!(!hub.admits("other", Some("secret-1")));

    // connections_per_ip == 0 disables per-IP limit (kills > -> >= in counted)
    let hub_unlimited = SignalHub::new();
    hub_unlimited.set_limits(LimitsConfig {
        connections_per_ip: 0,
        ..LimitsConfig::default()
    });
    let ip: std::net::IpAddr = "203.0.113.42".parse().unwrap();
    let _p1 = hub_unlimited.register_from("p1".into(), "r".into(), 8, Some(ip)).await.unwrap();
    let _p2 = hub_unlimited.register_from("p2".into(), "r".into(), 8, Some(ip)).await.unwrap();

    // Partial release: 2 slots, a & b take them, a leaves (1 still held), c takes 2nd, d rejected
    let hub_lim = SignalHub::new();
    hub_lim.set_limits(LimitsConfig {
        connections_per_ip: 2,
        ..LimitsConfig::default()
    });
    let _a = hub_lim.register_from("a".into(), "r".into(), 8, Some(ip)).await.unwrap();
    let _b = hub_lim.register_from("b".into(), "r".into(), 8, Some(ip)).await.unwrap();
    hub_lim.unregister("a", "r").await;
    let _c = hub_lim.register_from("c".into(), "r".into(), 8, Some(ip)).await.unwrap();
    assert_eq!(
        hub_lim.register_from("d".into(), "r".into(), 8, Some(ip)).await.unwrap_err(),
        SignalError::TooManyFromAddress
    );
}

mod edge_cases {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn route_is_some_only_for_p2p_signals() {
        let o = offer("a", "b");
        assert_eq!(o.route().map(|(f, t)| (f.as_str(), t.as_str())), Some(("a", "b")));
        let ice = SignalMsg::Ice {
            from: "a".into(),
            to: "b".into(),
            candidate: "candidate:1".into(),
            sdp_mid: None,
            sdp_mline_index: None,
        };
        assert!(ice.route().is_some());
        let ans = SignalMsg::Answer { from: "a".into(), to: "b".into(), sdp: "v=0".into() };
        assert!(ans.route().is_some());
        assert!(SignalMsg::PeerLeft { peer_id: "a".into() }.route().is_none());
        assert!(SignalMsg::Error { message: "x".into() }.route().is_none());
        assert!(SignalMsg::Join { room: "r".into(), peer_id: "a".into() }.route().is_none());
    }

    #[test]
    fn malformed_frames_are_rejected_by_decoder() {
        for bad in [
            "", "{}", "null", "[]", r#"{"type":"offer"}"#, r#"{"type":"nope"}"#,
            r#"{"type":"ice","from":"a","to":"b"}"#,
            r#"{"type":"ice","from":"a","to":"b","candidate":"c","sdp_mline_index":70000}"#,
            r#"{"type":"offer","from":1,"to":"b","sdp":"x"}"#,
        ] {
            assert!(serde_json::from_str::<SignalMsg>(bad).is_err(), "{bad}");
        }
        // Optional ICE fields default.
        let ok: SignalMsg =
            serde_json::from_str(r#"{"type":"ice","from":"a","to":"b","candidate":"c"}"#).unwrap();
        assert!(matches!(ok, SignalMsg::Ice { sdp_mid: None, sdp_mline_index: None, .. }));
    }

    #[tokio::test]
    async fn id_validation_boundaries() {
        let hub = SignalHub::new();
        let max = "x".repeat(crate::types::MAX_ID_LEN);
        let over = "x".repeat(crate::types::MAX_ID_LEN + 1);
        assert!(hub.register(max.as_str().into(), "r".into(), 8).await.is_ok());
        for (p, r) in [("", "r"), ("p", ""), ("server", "r")] {
            assert_eq!(
                hub.register(p.into(), r.into(), 8).await.unwrap_err(),
                SignalError::InvalidId
            );
        }
        assert_eq!(
            hub.register(over.as_str().into(), "r".into(), 8).await.unwrap_err(),
            SignalError::InvalidId
        );
        assert_eq!(
            hub.register("p".into(), over.as_str().into(), 8).await.unwrap_err(),
            SignalError::InvalidId
        );
        assert_eq!(hub.peer_count(), 1);
    }

    #[tokio::test]
    async fn send_to_errors_for_missing_full_and_closed() {
        let hub = SignalHub::new();
        assert_eq!(
            hub.send_to("ghost", offer("a", "ghost")).await.unwrap_err(),
            SignalError::PeerNotFound("ghost".into())
        );
        let rx = hub.register("b".into(), "r".into(), 8).await.unwrap();
        for _ in 0..8 {
            hub.send_to("b", offer("a", "b")).await.unwrap();
        }
        assert_eq!(
            hub.send_to("b", offer("a", "b")).await.unwrap_err(),
            SignalError::ChannelFull("b".into())
        );
        drop(rx);
        assert_eq!(
            hub.send_to("b", offer("a", "b")).await.unwrap_err(),
            SignalError::ChannelClosed("b".into())
        );
    }

    #[tokio::test]
    async fn broadcast_excludes_and_unknown_room_is_noop() {
        let hub = SignalHub::new();
        let mut a = hub.register("a".into(), "r".into(), 8).await.unwrap();
        let mut b = hub.register("b".into(), "r".into(), 8).await.unwrap();
        hub.broadcast_room("none", None, &SignalMsg::PeerLeft { peer_id: "z".into() }).await;
        hub.broadcast_room("r", Some("a"), &SignalMsg::PeerJoined { peer_id: "a".into() }).await;
        assert!(a.try_recv().is_err());
        assert!(matches!(b.try_recv(), Ok(SignalMsg::PeerJoined { .. })));
    }

    #[tokio::test]
    async fn may_signal_is_room_scoped() {
        let hub = SignalHub::new();
        let _a = hub.register("a".into(), "r1".into(), 8).await.unwrap();
        let _b = hub.register("b".into(), "r2".into(), 8).await.unwrap();
        assert!(hub.may_signal("r1", "server").await);
        assert!(hub.may_signal("r1", "a").await);
        assert!(!hub.may_signal("r1", "b").await);
        assert!(!hub.may_signal("nope", "a").await);
    }

    #[tokio::test]
    async fn duplicate_peer_rejected_and_unregister_is_idempotent() {
        let hub = SignalHub::new();
        let _a = hub.register("a".into(), "r".into(), 8).await.unwrap();
        assert_eq!(
            hub.register("a".into(), "r2".into(), 8).await.unwrap_err(),
            SignalError::PeerAlreadyExists("a".into())
        );
        hub.unregister("a", "r").await;
        hub.unregister("a", "r").await;
        assert_eq!(hub.peer_count(), 0);
        assert!(hub.room_peers("r").await.is_empty());
    }

    #[tokio::test]
    async fn first_credentials_and_limits_win() {
        let hub = SignalHub::new();
        hub.require_credentials(Arc::new(|_, t| t == Some("a")));
        hub.require_credentials(Arc::new(|_, _| true));
        assert!(hub.admits("r", Some("a")));
        assert!(!hub.admits("r", Some("b")));
        assert!(!hub.admits("r", None));
    }

    #[tokio::test]
    async fn router_rejects_missing_or_bad_token_with_401() {
        let hub = Arc::new(SignalHub::new());
        hub.require_credentials(Arc::new(|_, t| t == Some("ok")));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = signaling_router(hub.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        for path in ["/ws/r/p", "/ws/r/p?token=bad"] {
            let mut s = TcpStream::connect(addr).await.unwrap();
            let req = format!(
                "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut buf = vec![0u8; 64];
            let n = s.read(&mut buf).await.unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).contains("401"), "{path}");
        }
        assert_eq!(hub.peer_count(), 0);
    }

    proptest! {
        #[test]
        fn id_validity_matches_rule(p in ".{0,80}", r in ".{0,80}") {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let hub = SignalHub::new();
            let ok = |s: &str| !s.is_empty() && s.len() <= crate::types::MAX_ID_LEN;
            let res = rt.block_on(hub.register(p.as_str().into(), r.as_str().into(), 8));
            let expect = ok(&p) && ok(&r) && p != "server";
            prop_assert_eq!(res.is_ok(), expect);
        }

        #[test]
        fn limit_never_exceeded(limit in 1u32..6, n in 1usize..12) {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            rt.block_on(async {
                let hub = SignalHub::new();
                hub.set_limits(LimitsConfig { connections_per_ip: limit, ..LimitsConfig::default() });
                let ip: std::net::IpAddr = "203.0.113.50".parse().unwrap();
                let mut keep = Vec::new();
                for i in 0..n {
                    if let Ok(rx) = hub.register_from(format!("p{i}").as_str().into(), "r".into(), 8, Some(ip)).await {
                        keep.push(rx);
                    }
                }
                assert_eq!(keep.len(), n.min(limit as usize));
            });
        }
    }
}
