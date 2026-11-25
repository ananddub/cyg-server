use super::*;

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
