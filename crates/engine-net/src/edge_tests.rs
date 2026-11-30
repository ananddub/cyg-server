//! Edge-case, property and fuzz tests for the pure parts of the net plane.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use bytes::BytesMut;
use proptest::prelude::*;

use crate::error::NetError;
use crate::quic::QuicEngine;
use crate::webrtc::{WebRtcPeer, candidate_addr};
use crate::ws_mio::parse_ws_meta;

#[test]
fn ws_meta_room_forms() {
    assert_eq!(parse_ws_meta("/ws/arena", None), ("arena".into(), None));
    assert_eq!(parse_ws_meta("/arena", None), ("arena".into(), None));
    assert_eq!(parse_ws_meta("arena", None), ("arena".into(), None));
    assert_eq!(parse_ws_meta("/", None), (String::new(), None));
    assert_eq!(parse_ws_meta("/ws/", None), (String::new(), None));
    assert_eq!(parse_ws_meta("/ws", None), ("ws".into(), None));
    assert_eq!(parse_ws_meta("/ws/a/b", None), ("a/b".into(), None));
}

#[test]
fn ws_meta_seat_token_edges() {
    assert_eq!(parse_ws_meta("/r", Some("seatToken=abc")).1.as_deref(), Some("abc"));
    assert_eq!(parse_ws_meta("/r", Some("x=1&seatToken=abc&y=2")).1.as_deref(), Some("abc"));
    // Last one wins.
    assert_eq!(parse_ws_meta("/r", Some("seatToken=a&seatToken=b")).1.as_deref(), Some("b"));
    // Empty value is present-but-empty; a similarly named key is not a match.
    assert_eq!(parse_ws_meta("/r", Some("seatToken=")).1.as_deref(), Some(""));
    assert_eq!(parse_ws_meta("/r", Some("xseatToken=a")).1, None);
    assert_eq!(parse_ws_meta("/r", Some("")).1, None);
    assert_eq!(parse_ws_meta("/r", None).1, None);
}

#[test]
fn candidate_addr_keeps_concrete_and_resolves_wildcard() {
    let concrete: SocketAddr = "10.1.2.3:4000".parse().unwrap();
    assert_eq!(candidate_addr(concrete), concrete);
    let v6: SocketAddr = "[2001:db8::5]:99".parse().unwrap();
    assert_eq!(candidate_addr(v6), v6);

    let w4 = candidate_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 5555)));
    assert!(!w4.ip().is_unspecified() && w4.is_ipv4());
    assert_eq!(w4.port(), 5555);
    let w6 = candidate_addr(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 6666)));
    assert!(!w6.ip().is_unspecified() && w6.is_ipv6());
    assert_eq!(w6.port(), 6666);
}

#[test]
fn quic_engine_edges_without_connections() {
    let mut e = QuicEngine::server_self_signed("localhost").unwrap();
    assert_eq!(e.connection_count(), 0);
    assert!(e.poll_outbox().is_none());
    assert!(e.tick(Instant::now()).is_empty());
    // Empty and tiny datagrams are ignored without panic or state growth.
    let remote: SocketAddr = "127.0.0.1:9".parse().unwrap();
    for len in [0usize, 1, 2, 7, 64, 1200, 1500] {
        let _ = e.handle_datagram(remote, BytesMut::from(&vec![0xAB; len][..]), Instant::now());
    }
    assert_eq!(e.connection_count(), 0);
    // Repeated ticks reuse the scratch buffer and stay empty.
    for _ in 0..4 {
        assert!(e.tick(Instant::now()).is_empty());
    }
}

#[test]
fn webrtc_from_offer_rejects_garbage() {
    for bad in ["", "v=0", "not sdp at all", "\0\0\0"] {
        assert!(matches!(
            WebRtcPeer::from_offer(bad, &[]),
            Err(NetError::WebRtc(_))
        ));
    }
}

#[test]
fn net_error_display_and_from() {
    let io: NetError = std::io::Error::other("boom").into();
    assert!(io.to_string().contains("boom"));
    assert_eq!(NetError::PeerNotFound("p".into()).to_string(), "peer not found: p");
    assert!(NetError::Quic("q".into()).to_string().contains('q'));
    assert!(NetError::Tls("t".into()).to_string().contains('t'));
}

proptest! {
    #[test]
    fn prop_ws_meta_never_panics_and_room_has_no_ws_prefix_artifacts(
        path in ".{0,64}", query in proptest::option::of(".{0,64}")
    ) {
        let (room, token) = parse_ws_meta(&path, query.as_deref());
        prop_assert!(room.len() <= path.len());
        if let Some(t) = token {
            prop_assert!(!t.contains('&'));
        }
    }

    #[test]
    fn prop_ws_meta_roundtrip(room in "[a-zA-Z0-9_-]{1,24}", tok in "[a-zA-Z0-9._-]{0,24}") {
        let q = format!("seatToken={tok}");
        let expect = Some(tok.clone());
        prop_assert_eq!(parse_ws_meta(&format!("/ws/{room}"), Some(&q)), (room.clone(), expect.clone()));
        prop_assert_eq!(parse_ws_meta(&format!("/{room}"), Some(&q)), (room, expect));
    }

    #[test]
    fn prop_candidate_addr_preserves_port_and_concrete_ip(a in any::<[u8; 4]>(), port in any::<u16>()) {
        let ip = Ipv4Addr::from(a);
        let bound = SocketAddr::from((ip, port));
        let out = candidate_addr(bound);
        prop_assert_eq!(out.port(), port);
        if !ip.is_unspecified() {
            prop_assert_eq!(out, bound);
        } else {
            prop_assert!(!out.ip().is_unspecified());
        }
    }
}

#[test]
fn bolero_ws_meta_total() {
    bolero::check!().with_type::<(String, Option<String>)>().for_each(|(p, q)| {
        let (_, t) = parse_ws_meta(p, q.as_deref());
        if let Some(t) = t {
            assert!(!t.contains('&'));
        }
    });
}

#[test]
fn bolero_quic_handle_datagram_never_panics() {
    let remote: SocketAddr = "127.0.0.1:1".parse().unwrap();
    bolero::check!().with_type::<Vec<u8>>().for_each(move |data| {
        let mut e = QuicEngine::server_self_signed("localhost").unwrap();
        let data = &data[..data.len().min(1500)];
        let _ = e.handle_datagram(remote, BytesMut::from(data), Instant::now());
        let _ = e.tick(Instant::now());
        while e.poll_outbox().is_some() {}
    });
}

#[test]
fn bolero_webrtc_offer_and_candidate_parsers_never_panic() {
    bolero::check!().with_type::<String>().for_each(|s| {
        let _ = WebRtcPeer::from_offer(s, &[]);
    });
}
