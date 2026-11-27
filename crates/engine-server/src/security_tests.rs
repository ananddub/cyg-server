//! Per-address limits, signaling credentials, TLS and encrypted UDP, against the
//! real network thread.

use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cyg_client::session::{Heartbeat, ReconnectPolicy};
use cyg_client::{ClientEvent, ClientState};
use engine_config::{GameConfig, LimitsConfig, TlsConfig};
use engine_signaling::ClientAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls;

use crate::GameHost;
use crate::matchmake::{MatchmakeState, matchmake_router};
use crate::net::PumpOptions;
use crate::review_tests::{ECHO_WAT, Server, wait_until};

/// Limits that also apply to this machine, where the tests run.
fn limited(connections: u32) -> LimitsConfig {
    LimitsConfig {
        connections_per_ip: connections,
        exempt_loopback: false,
        ..LimitsConfig::default()
    }
}

#[test]
fn one_address_holds_only_its_share_of_connections() {
    let options = PumpOptions {
        limits: limited(2),
        ..PumpOptions::default()
    };
    let server = Server::start(GameConfig::default(), None, options);
    let open = || tungstenite::connect(format!("ws://{}/ws/share", server.ws));
    let (first, _) = open().unwrap();
    let _second = open().unwrap();
    wait_until("two seated", || server.connected("share") == 2);
    assert!(open().is_err(), "a third connection was accepted");

    // Other transports draw on the same share.
    let mut native = ClientState::new();
    native.connect_udp(&server.udp.to_string()).unwrap();
    native.send_input_net(false, 1, b"x");
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(server.connected("lobby_room"), 0);

    // A connection that ends gives its place back.
    drop(first);
    wait_until("place freed", || server.connected("share") == 1);
    let _third = open().unwrap();
    wait_until("seated again", || server.connected("share") == 2);
}

#[test]
fn udp_clients_of_one_address_share_the_limit() {
    let options = PumpOptions {
        limits: limited(3),
        ..PumpOptions::default()
    };
    let server = Server::start(GameConfig::default(), None, options);
    let mut clients: Vec<ClientState> = (0..8)
        .map(|_| {
            let mut client = ClientState::new();
            client.connect_udp(&server.udp.to_string()).unwrap();
            client.send_input_net(false, 1, b"x");
            client
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    for client in &mut clients {
        client.poll_net();
    }
    assert_eq!(server.connected("lobby_room"), 3);
}

/// The status of one `POST` over a new connection.
async fn post(address: SocketAddr, path: &str) -> u16 {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

async fn serve_matchmaking(limits: LimitsConfig) -> SocketAddr {
    let rooms = Arc::new(engine_manager::RoomRegistry::new(100));
    let app = matchmake_router(MatchmakeState::new(rooms, 64, 1).with_address_limits(limits));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let app = app.into_make_service_with_connect_info::<ClientAddr>();
        let _ = axum::serve(listener, app).await;
    });
    address
}

#[tokio::test]
async fn one_address_may_only_ask_for_matches_so_often() {
    let limits = LimitsConfig {
        matchmake_per_ip_per_second: 1,
        matchmake_burst_per_ip: 3,
        exempt_loopback: false,
        ..LimitsConfig::default()
    };
    let address = serve_matchmaking(limits).await;
    let mut statuses = Vec::new();
    for _ in 0..5 {
        statuses.push(post(address, "/matchmake/joinOrCreate/busy").await);
    }
    assert_eq!(statuses, [200, 200, 200, 429, 429]);

    let lenient = serve_matchmaking(LimitsConfig {
        exempt_loopback: true,
        ..limits
    })
    .await;
    for _ in 0..5 {
        assert_eq!(post(lenient, "/matchmake/joinOrCreate/busy").await, 200);
    }
}

/// The status of a WebSocket upgrade request.
async fn upgrade(address: SocketAddr, path: &str) -> u16 {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    let line = String::from_utf8(head).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn signaling_needs_a_token_when_seats_do() {
    let rooms = Arc::new(engine_manager::RoomRegistry::new(10));
    let now = engine_bus::clock::mono_ns() / 1_000_000;
    rooms.create_room("arena", "arena", 4, false, now).unwrap();
    let seat = rooms
        .reserve_seat_ticket("arena", now, 15_000)
        .unwrap()
        .token;
    let secret = "an-identity-secret-of-length";
    let identity = {
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let head = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256"}"#);
        let body = URL_SAFE_NO_PAD.encode(r#"{"sub":"p","exp":4102444800}"#);
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
        let signed = format!("{head}.{body}");
        let tag = ring::hmac::sign(&key, signed.as_bytes());
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(tag))
    };

    let hub = Arc::new(engine_signaling::SignalHub::new());
    hub.require_credentials(crate::auth::signaling_authorizer(
        rooms.clone(),
        secret.into(),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = engine_signaling::signaling_router(hub);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    assert_eq!(upgrade(address, "/ws/arena/a").await, 401);
    assert_eq!(upgrade(address, "/ws/arena/a?token=guess").await, 401);
    let elsewhere = format!("/ws/other/a?token={seat}");
    assert_eq!(upgrade(address, &elsewhere).await, 401);
    let seated = format!("/ws/arena/a?token={seat}");
    assert_eq!(upgrade(address, &seated).await, 101);
    let known = format!("/ws/anywhere/b?token={identity}");
    assert_eq!(upgrade(address, &known).await, 101);
    // Signaling does not use the ticket up: the seat is still to be taken.
    assert!(rooms.claim_seat_ticket(&seat, now).is_ok());
    assert_eq!(upgrade(address, &seated.replace("/a?", "/c?")).await, 401);
}

/// A fresh self-signed certificate for this machine, in files that are removed
/// when it is dropped.
struct Certificate {
    directory: PathBuf,
    pem: String,
    der: Vec<u8>,
    files: TlsConfig,
}

impl Certificate {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let names = vec!["127.0.0.1".to_string(), "localhost".to_string()];
        let made = rcgen::generate_simple_self_signed(names).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "cyg-tls-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let files = TlsConfig {
            cert_file: directory.join("cert.pem"),
            key_file: directory.join("key.pem"),
        };
        std::fs::write(&files.cert_file, made.cert.pem()).unwrap();
        std::fs::write(&files.key_file, made.signing_key.serialize_pem()).unwrap();
        Self {
            directory,
            pem: made.cert.pem(),
            der: made.cert.der().to_vec(),
            files,
        }
    }

    fn config(&self) -> GameConfig {
        GameConfig {
            tls: self.files.clone(),
            ..GameConfig::default()
        }
    }

    fn trusting_client(&self) -> ClientState {
        let mut client = ClientState::new();
        assert!(client.trust_certificate(self.pem.as_bytes()));
        client
    }
}

impl Drop for Certificate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn once() -> ReconnectPolicy {
    ReconnectPolicy {
        enabled: false,
        ..ReconnectPolicy::default()
    }
}

/// Poll until the client is seated (`true`) or has given up (`false`).
fn seated(client: &mut ClientState) -> bool {
    let mut outcome = None;
    wait_until("an answer to the join", || {
        client.poll_net();
        while let Some(event) = client.pop_event() {
            match event {
                ClientEvent::Joined { .. } => outcome = Some(true),
                ClientEvent::AttemptFailed { .. } | ClientEvent::Left { .. } => {
                    outcome = Some(false);
                }
                _ => {}
            }
        }
        outcome.is_some()
    });
    outcome.unwrap()
}

#[test]
fn native_clients_play_over_wss() {
    let certificate = Certificate::new();
    let server = Server::start(certificate.config(), Some(ECHO_WAT), PumpOptions::default());
    let url = format!("wss://{}/ws/secure", server.ws);
    let mut client = certificate.trusting_client();
    client.join_ws(&url, once(), Heartbeat::default()).unwrap();
    assert!(seated(&mut client));

    // Far more than one TLS record each way, in order.
    let blob = |i: u8| vec![i; 12_000];
    for i in 0..40 {
        assert!(client.send_msg_net("blob", &blob(i)));
    }
    let mut received = Vec::new();
    wait_until("every echo", || {
        client.poll_net();
        while let Some(event) = client.pop_event() {
            if let ClientEvent::Message { kind, payload } = event
                && kind == "blob"
            {
                received.push(payload);
            }
        }
        received.len() >= 40
    });
    for (i, payload) in received.iter().enumerate() {
        assert_eq!(payload, &blob(i as u8), "echo {i}");
    }

    client.leave_net();
    wait_until("seat freed", || {
        client.poll_net();
        server.connected("secure") == 0
    });
}

#[test]
fn wss_refuses_unknown_certificates_and_plain_connections() {
    let certificate = Certificate::new();
    let server = Server::start(certificate.config(), None, PumpOptions::default());
    let url = format!("wss://{}/ws/secure", server.ws);

    let mut stranger = ClientState::new();
    stranger
        .join_ws(&url, once(), Heartbeat::default())
        .unwrap();
    assert!(!seated(&mut stranger));
    // Trusting a different certificate is no help.
    let mut misled = Certificate::new().trusting_client();
    misled.join_ws(&url, once(), Heartbeat::default()).unwrap();
    assert!(!seated(&mut misled));

    assert!(tungstenite::connect(format!("ws://{}/ws/secure", server.ws)).is_err());
    assert_eq!(server.connected("secure"), 0);
    assert!(!ClientState::new().trust_certificate(b"not a certificate"));
}

#[test]
fn half_configured_tls_is_refused() {
    let certificate = Certificate::new();
    let mut cfg = certificate.config();
    cfg.tls.key_file = PathBuf::new();
    assert!(GameHost::boot(cfg).is_err());
    let mut cfg = certificate.config();
    cfg.tls.key_file = cfg.tls.cert_file.clone();
    assert!(GameHost::boot(cfg).is_err());
}

/// A free UDP port whose successor is free for TCP, and a free TCP port.
fn free_ports() -> (u16, u16) {
    loop {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let game = udp.local_addr().unwrap().port();
        let Some(next) = game.checked_add(1) else {
            continue;
        };
        if TcpListener::bind(("127.0.0.1", next)).is_err() {
            continue;
        }
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        return (game, web.local_addr().unwrap().port());
    }
}

/// One HTTPS request: the status and the body.
async fn https(
    certificate: &Certificate,
    address: SocketAddr,
    request: &str,
) -> std::io::Result<(u16, String)> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate.der.clone().into()).unwrap();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let socket = tokio::net::TcpStream::connect(address).await?;
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let mut stream = connector.connect(name, socket).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk));
        match read.await? {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&chunk[..n]),
            Err(error) => return Err(error),
        }
        // Only a `200` here is followed by the server closing; upgrades and
        // refusals leave the connection open after the head.
        if !response.starts_with(b"HTTP/1.1 200") && response.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let response = String::from_utf8_lossy(&response).into_owned();
    let status = response
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    Ok((status, body))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_whole_server_speaks_tls() {
    let certificate = Certificate::new();
    let (game, web) = free_ports();
    let mut cfg = certificate.config();
    cfg.port = game;
    cfg.web_port = web;
    cfg.wasm_pooling = false;
    cfg.require_seat_ticket = true;
    cfg.require_udp_encryption = true;
    let host = GameHost::boot(cfg).unwrap();
    host.start_simulation(None);
    let rooms = host.rooms.clone();
    let serving = tokio::spawn(host.serve_until_shutdown());
    let address: SocketAddr = format!("127.0.0.1:{web}").parse().unwrap();

    let ready = format!("GET /readyz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    let mut up = false;
    for _ in 0..200 {
        if https(&certificate, address, &ready)
            .await
            .is_ok_and(|r| r.0 == 200)
        {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(up, "no HTTPS answer");

    // Plain HTTP gets nothing.
    let mut plain = tokio::net::TcpStream::connect(address).await.unwrap();
    plain.write_all(ready.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), plain.read_to_end(&mut answer))
        .await
        .expect("a plain request is hung up on");
    assert!(!answer.starts_with(b"HTTP/"), "{answer:?}");

    let seat_request = format!(
        "POST /matchmake/joinOrCreate/relay HTTP/1.1\r\nHost: {address}\r\n\
         Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let (status, body) = https(&certificate, address, &seat_request).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let seat: serde_json::Value = serde_json::from_str(&body).unwrap();
    let token = seat["seatToken"].as_str().unwrap();
    let ws_port = seat["wsPort"].as_u64().unwrap();
    let room = seat["roomId"].as_str().unwrap();

    // Signaling is guarded because seats are.
    let signal = |query: &str| {
        format!(
            "GET /ws/{room}/me{query} HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )
    };
    let refused = https(&certificate, address, &signal("")).await;
    assert_eq!(refused.unwrap().0, 401);
    let allowed = https(&certificate, address, &signal(&format!("?token={token}"))).await;
    assert_eq!(allowed.unwrap().0, 101);

    let url = format!("wss://127.0.0.1:{ws_port}/ws/{room}?seatToken={token}");
    let mut client = certificate.trusting_client();
    client.join_ws(&url, once(), Heartbeat::default()).unwrap();
    assert!(tokio::task::block_in_place(|| seated(&mut client)));
    assert_eq!(rooms.get(room).map(|r| r.connected), Some(1));

    // The key for encrypted UDP comes with the seat.
    let (_, body) = https(&certificate, address, &seat_request).await.unwrap();
    let second: serde_json::Value = serde_json::from_str(&body).unwrap();
    let credential = second["udpCredential"].as_str().unwrap();
    let udp = format!("127.0.0.1:{}", second["udpPort"]);
    let mut native = ClientState::new();
    native
        .join_udp_secure(&udp, credential, once(), Heartbeat::default())
        .unwrap();
    assert!(tokio::task::block_in_place(|| seated(&mut native)));
    serving.abort();
}
