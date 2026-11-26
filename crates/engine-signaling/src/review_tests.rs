//! A signaling socket may only speak for itself, inside its own room.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{SignalHub, SignalMsg, signaling_router};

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
