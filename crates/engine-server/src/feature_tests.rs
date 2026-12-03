//! Matchmaking, authentication, leave, ping and webhook behaviour.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use cyg_client::{ClientEvent, ClientState};
use engine_bus::WebhookRequest;
use engine_config::{AuthConfig, GameConfig, RoomVariantDef, WebhookConfig};
use engine_manager::RoomRegistry;
use engine_net::MioUdpTransport;
use ring::hmac;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::auth::{AuthError, verify_hs256};
use crate::matchmake::{MatchmakeState, matchmake_router};
use crate::net::run_mio_udp_pump;
use crate::{GameHost, ServerError};

const SECRET: &[u8] = b"unit-test-secret-0123456789";

fn token(header: &str, claims: &str, secret: &[u8]) -> String {
    let body = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let tag = hmac::sign(&key, body.as_bytes());
    format!("{body}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
}

#[test]
fn jwt_verification_rejects_forgeries() {
    let header = r#"{"alg":"HS256"}"#;
    let good = token(header, r#"{"sub":"a","exp":2000}"#, SECRET);
    assert_eq!(verify_hs256(&good, SECRET, 1000).unwrap()["sub"], "a");

    let none = token(r#"{"alg":"none"}"#, r#"{"sub":"a","exp":2000}"#, SECRET);
    assert_eq!(verify_hs256(&none, SECRET, 1000), Err(AuthError::Algorithm));
    let unsigned = format!("{}.", good.rsplit_once('.').unwrap().0);
    assert!(verify_hs256(&unsigned, SECRET, 1000).is_err());
    assert_eq!(
        verify_hs256(&good, b"some-other-secret-value", 1000),
        Err(AuthError::Signature)
    );
    assert_eq!(verify_hs256(&good, SECRET, 3000), Err(AuthError::Expired));
    let eternal = token(header, r#"{"sub":"a"}"#, SECRET);
    assert_eq!(verify_hs256(&eternal, SECRET, 1000), Err(AuthError::Expired));
    let early = token(header, r#"{"exp":2000,"nbf":1500}"#, SECRET);
    assert_eq!(verify_hs256(&early, SECRET, 1000), Err(AuthError::Expired));

    // Swapping the payload breaks the signature.
    let other = token(header, r#"{"sub":"admin","exp":2000}"#, b"x");
    let parts: Vec<&str> = good.split('.').collect();
    let spliced = format!(
        "{}.{}.{}",
        parts[0],
        other.split('.').nth(1).unwrap(),
        parts[2]
    );
    assert_eq!(verify_hs256(&spliced, SECRET, 1000), Err(AuthError::Signature));
}

async fn serve(state: MatchmakeState) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = matchmake_router(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

async fn post(addr: SocketAddr, path: &str, headers: &str, body: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_joins_fill_rooms_before_creating_more() {
    let rooms = Arc::new(RoomRegistry::new(100));
    let addr = serve(MatchmakeState::new(rooms.clone(), 4, 1)).await;
    let joins: Vec<_> = (0..20)
        .map(|_| tokio::spawn(post(addr, "/matchmake/joinOrCreate/duel", "", "")))
        .collect();
    for join in joins {
        assert_eq!(join.await.unwrap().0, 200);
    }
    let list = rooms.list_rooms();
    assert_eq!(list.len(), 5);
    assert!(list.iter().all(|r| &*r.variant == "duel"));
}

#[tokio::test]
async fn type_settings_filter_sort_and_override_options() {
    let rooms = Arc::new(RoomRegistry::new(100));
    let mut def = RoomVariantDef {
        max_clients: Some(3),
        filter_by: vec!["map".into()],
        sort_by: vec!["clients:desc".into()],
        ..Default::default()
    };
    def.options.insert("ranked".into(), serde_json::json!(true));
    let state = MatchmakeState::new(rooms.clone(), 8, 1)
        .with_room_types([("arena".to_string(), def)].into());
    let addr = serve(state).await;
    let join = |method: &'static str, body: &'static str| async move {
        let (status, text) = post(addr, &format!("/matchmake/{method}/arena"), "", body).await;
        assert_eq!(status, 200, "{text}");
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["roomId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let sparse = join("create", r#"{"map":"a","ranked":false}"#).await;
    let busy = join("create", r#"{"map":"a"}"#).await;
    assert_ne!(sparse, busy);
    post(addr, &format!("/matchmake/joinById/{busy}"), "", "").await;
    // Fullest room first.
    assert_eq!(join("join", r#"{"map":"a"}"#).await, busy);
    let elsewhere = join("joinOrCreate", r#"{"map":"b"}"#).await;
    assert!(elsewhere != busy && elsewhere != sparse);

    let meta = rooms.get(&sparse).unwrap();
    assert_eq!(meta.max_clients, 3);
    assert!(meta.options.unwrap().contains(r#""ranked":true"#));

    for bad in ["[1]", "{", "42"] {
        assert_eq!(post(addr, "/matchmake/create/arena", "", bad).await.0, 400);
    }
    let huge = format!(r#"{{"x":"{}"}}"#, "y".repeat(8_000));
    assert_eq!(post(addr, "/matchmake/create/arena", "", &huge).await.0, 413);
}

#[tokio::test]
async fn required_auth_rejects_anonymous_matchmaking() {
    let rooms = Arc::new(RoomRegistry::new(4));
    let state = MatchmakeState::new(rooms.clone(), 4, 1).with_auth(AuthConfig {
        jwt_secret: String::from_utf8(SECRET.to_vec()).unwrap(),
        required: true,
    });
    let addr = serve(state).await;
    let path = "/matchmake/create/vault";
    assert_eq!(post(addr, path, "", "").await.0, 401);
    assert!(rooms.list_rooms().is_empty());
    let jwt = token(r#"{"alg":"HS256"}"#, r#"{"exp":99999999999}"#, SECRET);
    let header = format!("Authorization: Bearer {jwt}\r\n");
    assert_eq!(post(addr, path, &header, "").await.0, 200);
}

#[test]
fn unusable_auth_and_webhook_settings_stop_the_boot() {
    let mut cfg = GameConfig::default();
    cfg.auth.required = true;
    assert!(matches!(
        GameHost::boot(cfg),
        Err(ServerError::AuthSecretMissing)
    ));
    let mut cfg = GameConfig::default();
    cfg.webhook.url = "ftp://example".into();
    assert!(matches!(
        GameHost::boot(cfg),
        Err(ServerError::InvalidWebhookUrl)
    ));
}

#[test]
fn native_client_can_ping_and_leave_without_a_seat_hold() {
    let mut cfg = GameConfig::default();
    cfg.wasm_pooling = false;
    let host = GameHost::boot(cfg).unwrap();
    // The room holds the seat of every dropped player.
    let wat = r#"(module
        (import "env" "host_allow_reconnection" (func $hold (param i32 i32)))
        (memory (export "memory") 1)
        (func (export "on_drop") (param i32) (call $hold (local.get 0) (i32.const 60))))"#;
    host.wasm.compile_and_cache("logic", wat.as_bytes()).unwrap();
    host.start_simulation(Some("logic".into()));
    let udp =
        MioUdpTransport::bind("127.0.0.1:0".parse().unwrap(), 1 << 18, 1 << 18, false).unwrap();
    let addr = udp.local_addr();
    let bus = host.bus.clone();
    host.supervisor.spawn_pinned("cyg-net-mio", 1, move |stop| {
        run_mio_udp_pump(udp, bus, "den".into(), stop);
    });

    let mut client = ClientState::new();
    client.connect_udp(&addr.to_string()).unwrap();
    client.send_input_net(true, 1, b"hello");
    let wait = |client: &mut ClientState, what: &str, done: &mut dyn FnMut(&mut ClientState) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            client.poll_net();
            if done(client) {
                break;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let connected = || host.rooms.get("den").map_or(0, |m| m.connected);
    wait(&mut client, "seat", &mut |_| connected() == 1);

    let ping = client.encode_ping(77);
    assert!(client.send_packet_net(&ping));
    wait(&mut client, "pong", &mut |c| {
        std::iter::from_fn(|| c.pop_event()).any(|e| e == ClientEvent::Pong { nonce: 77 })
    });

    assert!(client.leave_net());
    wait(&mut client, "seat freed", &mut |_| connected() == 0);
    host.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn webhooks_are_signed_time_out_and_flush_on_shutdown() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen_tx, mut seen) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let seen = seen_tx.clone();
            tokio::spawn(async move {
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                while !String::from_utf8_lossy(&data).ends_with('}') {
                    let n = socket.read(&mut buf).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                let request = String::from_utf8(data).unwrap();
                let stall = request.contains("\"event\":\"slow\"");
                seen.send(request).unwrap();
                if stall {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                let _ = socket
                    .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                    .await;
            });
        }
    });
    let bus = engine_bus::Bus::new(8, 8);
    let config = WebhookConfig {
        url: format!("http://{addr}/hook"),
        secret: "hook-secret-0123456789".into(),
        timeout_ms: 400,
        max_in_flight: 4,
    };
    let webhooks = crate::webhook::spawn(&config, bus.clone()).unwrap();
    let request = |id: i32, event: &str| WebhookRequest {
        room: "r".into(),
        room_type: "t".into(),
        room_instance: 1,
        request_id: id,
        event: event.into(),
        data: r#"{"n":1}"#.into(),
    };
    bus.webhooks.tx.send(request(1, "save")).unwrap();
    bus.webhooks.tx.send(request(2, "slow")).unwrap();
    // Queued immediately before shutdown.
    bus.webhooks.tx.send(request(3, "dispose")).unwrap();
    webhooks.finish(Duration::from_secs(3)).await;

    let mut replies: Vec<_> = bus.webhook_replies.rx.try_iter().collect();
    replies.sort_by_key(|r| r.request_id);
    let statuses: Vec<_> = replies.iter().map(|r| r.status).collect();
    assert_eq!(statuses, [201, 0, 201]);
    assert_eq!(replies[0].body, b"ok");

    let raw = seen.recv().await.unwrap();
    let header = |name: &str| {
        raw.lines()
            .find_map(|l| l.strip_prefix(name))
            .unwrap()
            .trim()
            .to_string()
    };
    let body = raw.split("\r\n\r\n").nth(1).unwrap();
    let key = hmac::Key::new(hmac::HMAC_SHA256, config.secret.as_bytes());
    let expected = crate::webhook::signature(
        &key,
        header("x-cyg-timestamp:").parse().unwrap(),
        body,
    );
    assert_eq!(header("x-cyg-signature:"), expected);
    assert!(body.contains(r#""data":{"n":1}"#), "{body}");
}

#[tokio::test]
async fn a_reservation_names_the_udp_port() {
    let rooms = Arc::new(RoomRegistry::new(4));
    let addr = serve(MatchmakeState::new(rooms, 4, 8081).with_udp_port(8080)).await;
    let (status, body) = post(addr, "/matchmake/joinOrCreate/arena", "", "").await;
    assert_eq!(status, 200, "{body}");
    let seat: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(seat["wsPort"], 8081);
    assert_eq!(seat["udpPort"], 8080);
}

#[tokio::test]
async fn a_reservation_carries_the_predict_wasm_url_only_when_configured() {
    let rooms = Arc::new(RoomRegistry::new(4));
    let addr = serve(MatchmakeState::new(rooms.clone(), 4, 8081)).await;
    let (_, body) = post(addr, "/matchmake/joinOrCreate/arena", "", "").await;
    let seat: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(seat.get("predictWasm").is_none(), "{body}");

    let addr = serve(MatchmakeState::new(rooms, 4, 8081).with_predict_wasm(Some("/game.predict.wasm".into()))).await;
    let (status, body) = post(addr, "/matchmake/joinOrCreate/arena", "", "").await;
    assert_eq!(status, 200, "{body}");
    let seat: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(seat["predictWasm"], "/game.predict.wasm");
}
