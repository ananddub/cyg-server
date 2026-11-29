use std::sync::atomic::Ordering;
use std::time::Duration;

use engine_bus::{BackendLink, BackendOut, Bus};
use engine_config::BackendWsConfig;
use futures_util::{SinkExt, StreamExt};
use ring::hmac;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use crate::backend_ws::{InboundFrame, ParseError, SUBPROTOCOL, parse_frame, spawn};
use crate::webhook::signature;

#[test]
fn parse_frame_valid_and_invalid_cases() {
    assert_eq!(
        parse_frame(
            br#"{"t":"helloAck","v":2,"bsid":"b-1","outHi":42,"heartbeatMs":5000}"#,
            4096
        ),
        Ok(InboundFrame::HelloAck {
            bsid: "b-1".into(),
            out_hi: 42,
            heartbeat_ms: Some(5000),
        })
    );
    assert_eq!(
        parse_frame(
            br#"{"t":"event","seq":7,"event":"ban_player","room":"r1","data":{"id":3}}"#,
            4096
        ),
        Ok(InboundFrame::Event {
            seq: 7,
            room: Some("r1".into()),
            room_type: None,
            event: "ban_player".into(),
            data: br#"{"id":3}"#.to_vec(),
        })
    );
    assert_eq!(
        parse_frame(br#"{"t":"ack","hi":99}"#, 4096),
        Ok(InboundFrame::Ack { hi: 99 })
    );
    assert_eq!(parse_frame(b"12345", 4), Err(ParseError::TooLarge));
    assert_eq!(parse_frame(&[0xff, 0xfe], 4096), Err(ParseError::InvalidUtf8));
    assert_eq!(parse_frame(b"not json", 4096), Err(ParseError::InvalidJson));
    assert_eq!(
        parse_frame(br#"{"t":"weird"}"#, 4096),
        Err(ParseError::UnknownType)
    );
    assert_eq!(
        parse_frame(br#"{"t":"event","seq":1,"event":"bad name!"}"#, 4096),
        Err(ParseError::BadEventName)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backend_ws_hmac_replay_inbound_ack_and_shutdown() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let secret = "super-secret-key-123456";
    let server_id = "gs-test-1";

    let server_task = tokio::spawn(async move {
        // Connection 1: verify HMAC headers & hello, receive seq 1, drop socket before acking seq 2!
        let (stream1, _) = listener.accept().await.unwrap();
        let mut saw_subprotocol = false;
        let mut hdr_sig = String::new();
        let mut hdr_ts = 0u64;
        let mut hdr_nonce = String::new();
        let mut ws1 = tokio_tungstenite::accept_hdr_async(
            stream1,
            |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
             mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                let h = req.headers();
                if let Some(p) = h.get("Sec-WebSocket-Protocol")
                    && p == SUBPROTOCOL
                {
                    saw_subprotocol = true;
                    resp.headers_mut()
                        .insert("Sec-WebSocket-Protocol", SUBPROTOCOL.parse().unwrap());
                }
                assert_eq!(h.get("X-Cyg-Server").unwrap(), server_id);
                hdr_ts = h.get("X-Cyg-Timestamp").unwrap().to_str().unwrap().parse().unwrap();
                hdr_nonce = h.get("X-Cyg-Nonce").unwrap().to_str().unwrap().to_string();
                hdr_sig = h.get("X-Cyg-Signature").unwrap().to_str().unwrap().to_string();
                Ok(resp)
            },
        )
        .await
        .unwrap();
        assert!(saw_subprotocol);
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let expected_sig = signature(&key, hdr_ts, &format!("{hdr_nonce}.{server_id}.GET /cyg"));
        assert_eq!(hdr_sig, expected_sig);

        let hello_txt = ws1.next().await.unwrap().unwrap().into_text().unwrap();
        let hello: serde_json::Value = serde_json::from_str(&hello_txt).unwrap();
        assert_eq!(hello["t"], "hello");
        assert_eq!(hello["v"], 2);
        assert_eq!(hello["sig"], expected_sig);

        ws1.send(Message::Text(
            serde_json::json!({"t":"helloAck","v":2,"bsid":"b-1","outHi":0,"heartbeatMs":5000})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

        // Receive seq 1 and seq 2, ack only seq 1, then drop connection!
        let ev1: serde_json::Value =
            serde_json::from_str(&ws1.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
        let ev2: serde_json::Value =
            serde_json::from_str(&ws1.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
        assert_eq!(ev1["seq"], 1);
        assert_eq!(ev1["event"], "e1");
        assert_eq!(ev2["seq"], 2);
        assert_eq!(ev2["event"], "e2");
        ws1.send(Message::Text(r#"{"t":"ack","hi":1}"#.into()))
            .await
            .unwrap();
        let _ = ws1.close(None).await;
        drop(ws1);

        // Connection 2: must replay seq 2 (not seq 1!), then test B->S event + ack
        let (stream2, _) = listener.accept().await.unwrap();
        let mut ws2 = tokio_tungstenite::accept_hdr_async(
            stream2,
            |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
             mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                resp.headers_mut()
                    .insert("Sec-WebSocket-Protocol", SUBPROTOCOL.parse().unwrap());
                Ok(resp)
            },
        )
        .await
        .unwrap();
        let _hello2 = ws2.next().await.unwrap().unwrap().into_text().unwrap();
        ws2.send(Message::Text(
            serde_json::json!({"t":"helloAck","v":2,"bsid":"b-1","outHi":1,"heartbeatMs":5000})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

        let replayed: serde_json::Value =
            serde_json::from_str(&ws2.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
        assert_eq!(replayed["seq"], 2);
        assert_eq!(replayed["event"], "e2");
        ws2.send(Message::Text(r#"{"t":"ack","hi":2}"#.into()))
            .await
            .unwrap();

        // Send B->S event seq 1
        ws2.send(Message::Text(
            serde_json::json!({"t":"event","seq":1,"event":"ban","room":"r1","data":{"id":9}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

        // Expect ack hi=1 once sim marks backend_in_done=1
        let ack_val = loop {
            match ws2.next().await.unwrap().unwrap() {
                Message::Text(txt) => break serde_json::from_str::<serde_json::Value>(&txt).unwrap(),
                Message::Ping(p) => {
                    let _ = ws2.send(Message::Pong(p)).await;
                }
                _ => {}
            }
        };
        assert_eq!(ack_val["t"], "ack");
        assert_eq!(ack_val["hi"], 1);

        // Expect bye on shutdown
        let bye_val = loop {
            match ws2.next().await.unwrap().unwrap() {
                Message::Text(txt) => break serde_json::from_str::<serde_json::Value>(&txt).unwrap(),
                Message::Ping(p) => {
                    let _ = ws2.send(Message::Pong(p)).await;
                }
                _ => {}
            }
        };
        assert_eq!(bye_val["t"], "bye");
    });

    let bus = Bus::new(64, 64);
    bus.backend_out
        .tx
        .try_send(BackendOut {
            room: "r1".into(),
            room_type: "battle".into(),
            room_instance: 1,
            event: "e1".into(),
            data: b"{}".to_vec(),
        })
        .unwrap();
    bus.backend_out
        .tx
        .try_send(BackendOut {
            room: "r1".into(),
            room_type: "battle".into(),
            room_instance: 1,
            event: "e2".into(),
            data: b"{}".to_vec(),
        })
        .unwrap();

    let mut cfg = BackendWsConfig::default();
    cfg.url = format!("ws://{addr}/cyg");
    cfg.secret = secret.into();
    cfg.server_id = server_id.into();
    cfg.reconnect_min_ms = 50;
    cfg.reconnect_max_ms = 100;
    cfg.ack_delay_ms = 10;

    let handle = spawn(&cfg, bus.clone()).unwrap();

    // Wait for B->S event seq 1 to arrive on bus.backend_in, then mark it done.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(msg) = bus.backend_in.rx.try_recv() {
            assert_eq!(msg.seq, 1);
            assert_eq!(msg.event, "ban");
            bus.backend_in_done.store(msg.seq, Ordering::Release);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for backend_in");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Give ws task a moment to send ack hi=1
    tokio::time::sleep(Duration::from_millis(50)).await;
    handle.finish(Duration::from_secs(2)).await;
    server_task.await.unwrap();
    assert_eq!(bus.backend_link.load(Ordering::Relaxed), BackendLink::Down as u8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backend_ws_gap_closes_4001_and_overflow_emits_dropped() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_hdr_async(
            stream,
            |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
             mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                resp.headers_mut()
                    .insert("Sec-WebSocket-Protocol", SUBPROTOCOL.parse().unwrap());
                Ok(resp)
            },
        )
        .await
        .unwrap();
        let _hello = ws.next().await.unwrap().unwrap();
        ws.send(Message::Text(
            r#"{"t":"helloAck","v":2,"bsid":"b-gap","outHi":0}"#.into(),
        ))
        .await
        .unwrap();

        // First receive the dropped notice + surviving outbox event
        let mut seen_dropped = false;
        let mut seen_last = false;
        for _ in 0..20 {
            if let Some(Ok(Message::Text(txt))) = ws.next().await {
                let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
                if v["event"] == "backend.dropped" {
                    seen_dropped = true;
                } else if v["event"] == "ev_19" {
                    seen_last = true;
                }
                if seen_dropped && seen_last {
                    break;
                }
            }
        }
        assert!(seen_dropped, "expected backend.dropped notice");
        assert!(seen_last, "expected latest event after overflow");

        // Send seq=5 (gap when in_hi==0) -> expect close 4001
        ws.send(Message::Text(
            r#"{"t":"event","seq":5,"event":"x","data":{}}"#.into(),
        ))
        .await
        .unwrap();
        let mut got_4001 = false;
        while let Some(msg) = ws.next().await {
            if let Ok(Message::Close(Some(CloseFrame { code, .. }))) = msg {
                assert_eq!(u16::from(code), 4001);
                got_4001 = true;
                break;
            }
        }
        assert!(got_4001, "expected close 4001 on sequence gap");
    });

    let bus = Bus::new(64, 64);
    for i in 0..20 {
        bus.backend_out
            .tx
            .try_send(BackendOut {
                room: "r1".into(),
                room_type: "battle".into(),
                room_instance: 1,
                event: format!("ev_{i}").into(),
                data: b"{}".to_vec(),
            })
            .unwrap();
    }

    let mut cfg = BackendWsConfig::default();
    cfg.url = format!("ws://{addr}/cyg");
    cfg.secret = "0123456789abcdef".into();
    cfg.server_id = "gs-gap".into();
    cfg.outbox_cap = 16;
    cfg.clamp();

    let handle = spawn(&cfg, bus.clone()).unwrap();
    server_task.await.unwrap();
    assert!(handle.metrics.out_dropped.load(Ordering::Relaxed) >= 4);
    handle.finish(Duration::from_secs(1)).await;
}

async fn accept_ws(
    listener: &TcpListener,
) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
    let (stream, _) = listener.accept().await.unwrap();
    tokio_tungstenite::accept_hdr_async(
        stream,
        |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
         mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
            resp.headers_mut()
                .insert("Sec-WebSocket-Protocol", SUBPROTOCOL.parse().unwrap());
            Ok(resp)
        },
    )
    .await
    .unwrap()
}

/// Overflow notice must be a regular outbox entry: strictly increasing seq on the wire, at the tail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backend_ws_overflow_notice_keeps_wire_seq_monotonic() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_task = tokio::spawn(async move {
        let mut ws = accept_ws(&listener).await;
        let _hello = ws.next().await.unwrap().unwrap();
        ws.send(Message::Text(r#"{"t":"helloAck","v":2,"bsid":"b","outHi":0}"#.into()))
            .await
            .unwrap();
        let mut seqs = Vec::new();
        let mut events = Vec::new();
        while seqs.len() < 17 {
            let Some(Ok(Message::Text(txt))) = ws.next().await else {
                continue;
            };
            let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
            if v["t"] == "event" {
                seqs.push(v["seq"].as_u64().unwrap());
                events.push(v["event"].as_str().unwrap().to_owned());
            }
        }
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "non-monotonic: {seqs:?}");
        assert_eq!(events.last().unwrap(), "backend.dropped");
    });
    let bus = Bus::new(64, 64);
    for i in 0..20 {
        bus.backend_out
            .tx
            .try_send(BackendOut {
                room: "r".into(),
                room_type: "t".into(),
                room_instance: 1,
                event: format!("ev_{i}").into(),
                data: b"{}".to_vec(),
            })
            .unwrap();
    }
    let mut cfg = BackendWsConfig::default();
    cfg.url = format!("ws://{addr}/cyg");
    cfg.secret = "0123456789abcdef".into();
    cfg.server_id = "gs-mono".into();
    cfg.outbox_cap = 16;
    cfg.clamp();
    let handle = spawn(&cfg, bus.clone()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), server_task)
        .await
        .unwrap()
        .unwrap();
    handle.finish(Duration::from_secs(1)).await;
}

/// A restarted backend (new `bsid`, seq restarts at 1) must not be acked from a stale `backend_in_done`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backend_ws_bsid_change_does_not_ack_before_sim_processes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bus = Bus::new(64, 64);
    let bus2 = bus.clone();
    let server_task = tokio::spawn(async move {
        // Session 1: backend "b1" sends seq 1..=3; sim processes them all.
        let mut ws = accept_ws(&listener).await;
        let _ = ws.next().await.unwrap().unwrap();
        ws.send(Message::Text(r#"{"t":"helloAck","v":2,"bsid":"b1","outHi":0}"#.into()))
            .await
            .unwrap();
        for s in 1..=3 {
            ws.send(Message::Text(
                format!(r#"{{"t":"event","seq":{s},"event":"x","data":{{}}}}"#).into(),
            ))
            .await
            .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        while let Ok(m) = bus2.backend_in.rx.try_recv() {
            bus2.backend_in_done.store(m.seq, Ordering::Release);
        }
        let mut hi = 0;
        while hi < 3 {
            if let Some(Ok(Message::Text(t))) = ws.next().await {
                let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                if v["t"] == "ack" {
                    hi = v["hi"].as_u64().unwrap();
                }
            }
        }
        drop(ws);

        // Session 2: backend restarted ("b2"), seq restarts at 1; sim has NOT processed it yet.
        let mut ws = accept_ws(&listener).await;
        let _ = ws.next().await.unwrap().unwrap();
        ws.send(Message::Text(r#"{"t":"helloAck","v":2,"bsid":"b2","outHi":0}"#.into()))
            .await
            .unwrap();
        ws.send(Message::Text(r#"{"t":"event","seq":1,"event":"y","data":{}}"#.into()))
            .await
            .unwrap();
        let early = tokio::time::timeout(Duration::from_millis(400), async {
            loop {
                if let Some(Ok(Message::Text(t))) = ws.next().await {
                    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                    if v["t"] == "ack" {
                        return v["hi"].as_u64().unwrap();
                    }
                }
            }
        })
        .await;
        assert!(early.is_err(), "acked before sim processed: {early:?}");
        while let Ok(m) = bus2.backend_in.rx.try_recv() {
            bus2.backend_in_done.store(m.seq, Ordering::Release);
        }
        let hi = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(Ok(Message::Text(t))) = ws.next().await {
                    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                    if v["t"] == "ack" {
                        return v["hi"].as_u64().unwrap();
                    }
                }
            }
        })
        .await
        .expect("ack after processing");
        assert_eq!(hi, 1);
    });
    let mut cfg = BackendWsConfig::default();
    cfg.url = format!("ws://{addr}/cyg");
    cfg.secret = "0123456789abcdef".into();
    cfg.server_id = "gs-bsid".into();
    cfg.reconnect_min_ms = 50;
    cfg.clamp();
    let handle = spawn(&cfg, bus.clone()).unwrap();
    tokio::time::timeout(Duration::from_secs(15), server_task)
        .await
        .unwrap()
        .unwrap();
    handle.finish(Duration::from_secs(1)).await;
}
