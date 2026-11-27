use crate::matchmake::{matchmake_path, reconnect_room_id, rooms_path, seat_url, ws_endpoint};

#[test]
fn paths_encode_room_names() {
    assert_eq!(
        matchmake_path("joinOrCreate", "game").as_deref(),
        Some("/matchmake/joinOrCreate/game")
    );
    assert_eq!(
        matchmake_path("joinById", "a b/c?d#é~(1)").as_deref(),
        Some("/matchmake/joinById/a%20b%2Fc%3Fd%23%C3%A9~(1)")
    );
    assert_eq!(matchmake_path("delete", "game"), None);
    assert_eq!(rooms_path(""), "/matchmake/rooms");
    assert_eq!(rooms_path("a&b"), "/matchmake/rooms?type=a%26b");
}

#[test]
fn a_seat_replaces_port_and_path_and_adds_the_token() {
    let url = seat_url("ws://example.test:3000", 8081, "/ws/arena_1", "seat-abc");
    assert_eq!(
        url.as_deref(),
        Some("ws://example.test:8081/ws/arena_1?seatToken=seat-abc")
    );
}

#[test]
fn parts_a_seat_does_not_name_are_kept() {
    let base = "wss://User@Example.TEST:9443/prefix?region=eu&seatToken=old#top";
    assert_eq!(
        seat_url(base, 0, "ws/r", "new token&").as_deref(),
        Some("wss://User@example.test:9443/ws/r?region=eu&seatToken=new+token%26#top")
    );
    assert_eq!(
        seat_url("ws://example.test", 81, "", "").as_deref(),
        Some("ws://example.test:81/")
    );
    // Nothing to apply: the address is used as it is.
    assert_eq!(
        seat_url("ws://example.test:3000", 0, "", "t").as_deref(),
        Some("ws://example.test:3000")
    );
}

#[test]
fn default_ports_are_dropped_and_ipv6_hosts_survive() {
    assert_eq!(
        seat_url("ws://example.test:3000", 80, "/ws/r", "").as_deref(),
        Some("ws://example.test/ws/r")
    );
    assert_eq!(
        seat_url("wss://example.test:3000", 443, "", "").as_deref(),
        Some("wss://example.test/")
    );
    assert_eq!(
        seat_url("ws://[::1]:3000", 0, "/ws/r", "").as_deref(),
        Some("ws://[::1]:3000/ws/r")
    );
    assert_eq!(
        seat_url("ws://[::1]", 9, "", "").as_deref(),
        Some("ws://[::1]:9/")
    );
}

#[test]
fn malformed_addresses_are_refused() {
    for base in [
        "",
        "example.test:3000",
        "ws://",
        "ws://:80",
        "ws://host:port",
        "ws://host:70000",
        "1ws://host",
        "ws://ho st",
    ] {
        assert_eq!(seat_url(base, 1, "", ""), None, "{base:?}");
    }
}

#[test]
fn a_reconnection_token_names_its_room() {
    let id = |token| reconnect_room_id(token);
    assert_eq!(
        id("ws://h:1/ws/arena_1?seatToken=t").as_deref(),
        Some("arena_1")
    );
    assert_eq!(id("wss://h/ws/a%20b").as_deref(), Some("a b"));
    assert_eq!(id("ws://h/other").as_deref(), Some("/other"));
    assert_eq!(id("http://h/ws/a"), None);
    assert_eq!(id("not a url"), None);
    assert_eq!(id("ws://h/ws/%zz"), None);
    assert_eq!(id("ws://h/ws/%ff"), None);
}

#[test]
fn only_websocket_addresses_can_be_connected_to() {
    let at = |url| ws_endpoint(url).map(|e| (e.secure, e.host, e.port));
    let plain = |host: &str, port| Some((false, host.to_owned(), port));
    assert_eq!(at("ws://h.test:81/ws/r?seatToken=t"), plain("h.test", 81));
    assert_eq!(at("ws://h.test/ws/r"), plain("h.test", 80));
    assert_eq!(at("ws://[::1]:9"), plain("::1", 9));
    assert_eq!(at("wss://h.test/ws/r"), Some((true, "h.test".into(), 443)));
    for url in ["http://h.test", "https://h.test", "h.test:81", ""] {
        assert_eq!(at(url), None, "{url:?}");
    }
}
