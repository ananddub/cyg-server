use super::*;

// ADVERSARIAL: signaling sender identity is client-controlled, never authenticated.
#[tokio::test]
async fn bug16_unregistered_sender_cannot_inject_into_server_sink() {
    let hub = SignalHub::new();
    let mut sink = hub.attach_server_sink();

    // "ghost" never registered; the hub has no authenticated sender identity.
    let res = hub
        .send_to(
            "server",
            SignalMsg::Offer {
                from: "ghost".into(),
                to: "server".into(),
                sdp: "v=0-spoof".into(),
            },
        )
        .await;

    assert!(
        res.is_err(),
        "BUG-16: unregistered peer injected a signaling Offer into the server sink (from=ghost)"
    );
    assert!(sink.try_recv().is_err());
}

#[test]
fn signal_msg_tagged_json_roundtrip() {
    let offer = SignalMsg::Offer {
        from: "alice".into(),
        to: "bob".into(),
        sdp: "v=0...".into(),
    };
    let json = serde_json::to_string(&offer).unwrap();
    assert!(json.contains("\"type\":\"offer\""));
    let decoded: SignalMsg = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, offer);
}

#[tokio::test]
async fn hub_register_route_and_unregister() {
    let hub = SignalHub::new();
    let mut rx_alice = hub.register("alice".into(), "room_1".into(), 16).await.unwrap();
    let mut rx_bob = hub.register("bob".into(), "room_1".into(), 16).await.unwrap();

    assert_eq!(hub.peer_count(), 2);
    assert_eq!(hub.room_peers("room_1").await.len(), 2);

    // Duplicate peer rejected
    assert_eq!(
        hub.register("alice".into(), "room_1".into(), 16).await.unwrap_err(),
        SignalError::PeerAlreadyExists("alice".into())
    );

    // Route Offer from Alice -> Bob
    hub.send_to(
        "bob",
        SignalMsg::Offer {
            from: "alice".into(),
            to: "bob".into(),
            sdp: "sdp-offer".into(),
        },
    )
    .await
    .unwrap();

    let got = rx_bob.recv().await.unwrap();
    assert!(matches!(got, SignalMsg::Offer { sdp, .. } if sdp == "sdp-offer"));

    // Broadcast PeerJoined excluding alice -> bob receives it, alice does not
    hub.broadcast_room(
        "room_1",
        Some("alice"),
        &SignalMsg::PeerJoined {
            peer_id: "alice".into(),
        },
    )
    .await;
    assert!(matches!(rx_bob.recv().await.unwrap(), SignalMsg::PeerJoined { .. }));
    assert!(rx_alice.try_recv().is_err());

    hub.unregister("alice", "room_1").await;
    hub.unregister("bob", "room_1").await;
    assert_eq!(hub.peer_count(), 0);
    assert!(hub.room_peers("room_1").await.is_empty());
}

#[tokio::test]
async fn server_sink_receives_offer_and_ice() {
    let hub = SignalHub::new();
    let mut server_rx = hub.attach_server_sink();
    let _rx_p1 = hub.register("player_1".into(), "room_1".into(), 16).await.unwrap();

    hub.send_to(
        "server",
        SignalMsg::Offer {
            from: "player_1".into(),
            to: "server".into(),
            sdp: "v=0-offer".into(),
        },
    )
    .await
    .unwrap();

    hub.send_to(
        "server",
        SignalMsg::Ice {
            from: "player_1".into(),
            to: "server".into(),
            candidate: "candidate:1 1 UDP 1 127.0.0.1 9000 typ host".into(),
            sdp_mid: Some("0".into()),
            sdp_mline_index: Some(0),
        },
    )
    .await
    .unwrap();

    assert!(matches!(
        server_rx.recv().await.unwrap(),
        SignalMsg::Offer { from, sdp, .. } if from == "player_1" && sdp == "v=0-offer"
    ));
    assert!(matches!(
        server_rx.recv().await.unwrap(),
        SignalMsg::Ice { from, .. } if from == "player_1"
    ));
}

#[test]
fn turmoil_deterministic_network_delay_and_partition() {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut sim = turmoil::Builder::new()
        .min_message_latency(Duration::from_millis(20))
        .max_message_latency(Duration::from_millis(80))
        .build();

    let hub = std::sync::Arc::new(SignalHub::new());
    let hub_srv = std::sync::Arc::clone(&hub);

    sim.host("server", move || {
        let hub = std::sync::Arc::clone(&hub_srv);
        async move {
            let mut server_rx = hub.attach_server_sink();
            let _rx_p1 = hub.register("p1".into(), "room_1".into(), 16).await.unwrap();
            let listener = turmoil::net::TcpListener::bind("0.0.0.0:9000").await?;
            loop {
                let (mut sock, _) = listener.accept().await?;
                let mut buf = [0u8; 512];
                let n = sock.read(&mut buf).await?;
                if n > 0
                    && let Ok(msg) = serde_json::from_slice::<SignalMsg>(&buf[..n])
                {
                    let _ = hub.send_to("server", msg).await;
                    if let Ok(got) = server_rx.try_recv() {
                        let out = serde_json::to_vec(&got).unwrap();
                        sock.write_all(&out).await?;
                    }
                }
            }
        }
    });

    sim.client("player", async {
        // 1. Partition network: connect must fail deterministically
        turmoil::partition("player", "server");
        assert!(turmoil::net::TcpStream::connect("server:9000").await.is_err());

        // 2. Repair network: reconnect and exchange real SignalMsg::Offer through SignalHub
        turmoil::repair("player", "server");
        let mut stream = turmoil::net::TcpStream::connect("server:9000").await?;
        let offer = SignalMsg::Offer {
            from: "p1".into(),
            to: "server".into(),
            sdp: "v=0-turmoil".into(),
        };
        stream.write_all(&serde_json::to_vec(&offer).unwrap()).await?;
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).await?;
        let echoed: SignalMsg = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(echoed, offer);
        Ok(())
    });

    sim.run().unwrap();
}
