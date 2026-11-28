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
