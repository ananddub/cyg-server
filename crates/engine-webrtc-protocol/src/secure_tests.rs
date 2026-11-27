use proptest::prelude::*;

use crate::secure::{ClientHandshake, Credential, SECURE_OVERHEAD, SecureLink, UdpSecret};

/// A connection made with a fresh credential: the client's and the server's end.
fn connect(secret: &UdpSecret, credential: &Credential) -> (SecureLink, SecureLink) {
    let handshake = ClientHandshake::new(credential).unwrap();
    let accepted = secret.accept(handshake.hello()).unwrap();
    assert!(
        accepted.welcome.len() < handshake.hello().len(),
        "amplifies"
    );
    (handshake.finish(&accepted.welcome).unwrap(), accepted.link)
}

fn issued(secret: &UdpSecret, token: &str) -> Credential {
    Credential::parse(&secret.issue(token).unwrap()).unwrap()
}

#[test]
fn both_ends_agree_and_nothing_shows_in_the_clear() {
    let secret = UdpSecret::random().unwrap();
    let token = "0123456789abcdef0123456789abcdef";
    let handshake = ClientHandshake::new(&issued(&secret, token)).unwrap();
    let accepted = secret.accept(handshake.hello()).unwrap();
    assert_eq!(accepted.seat_token, token);
    let hidden = |packet: &[u8]| !packet.windows(8).any(|w| w == &token.as_bytes()[..8]);
    assert!(hidden(handshake.hello()));

    let mut client = handshake.finish(&accepted.welcome).unwrap();
    let mut server = accepted.link;
    let up = client.seal(b"a command from the player").unwrap();
    assert_eq!(up.len(), 25 + SECURE_OVERHEAD);
    assert!(!up.windows(7).any(|w| w == b"command"));
    assert_eq!(server.open(&up).unwrap(), b"a command from the player");
    let down = server.seal(b"state").unwrap();
    assert_eq!(client.open(&down).unwrap(), b"state");
    // A packet does not work in the direction it came from.
    let own = client.seal(b"echo").unwrap();
    assert_eq!(client.open(&own), None);
}

#[test]
fn damaged_and_repeated_packets_are_refused() {
    let secret = UdpSecret::random().unwrap();
    let (mut client, mut server) = connect(&secret, &issued(&secret, "seat"));
    let packets: Vec<_> = (0..300u32)
        .map(|i| client.seal(&i.to_le_bytes()).unwrap())
        .collect();
    for byte in 0..packets[0].len() {
        let mut damaged = packets[0].clone();
        damaged[byte] ^= 1;
        assert_eq!(server.open(&damaged), None, "byte {byte}");
    }
    // Damage did not use up the genuine packet, which then works once.
    assert!(server.open(&packets[0]).is_some());
    assert_eq!(server.open(&packets[0]), None);
    // Late packets within the window arrive once each.
    assert!(server.open(&packets[200]).is_some());
    for i in [199, 150, 73] {
        assert!(server.open(&packets[i]).is_some(), "{i}");
        assert_eq!(server.open(&packets[i]), None, "{i} again");
    }
    // Too old to be told from a repeat.
    assert_eq!(server.open(&packets[72]), None);
    assert!(server.open(&packets[299]).is_some());
    assert_eq!(server.open(&packets[200]), None);
}

#[test]
fn each_connection_has_its_own_keys() {
    let secret = UdpSecret::random().unwrap();
    let credential = issued(&secret, "seat");
    let (mut first, _) = connect(&secret, &credential);
    let (_, mut second) = connect(&secret, &credential);
    assert_eq!(second.open(&first.seal(b"recorded").unwrap()), None);
}

#[test]
fn only_the_right_server_and_attempt_are_believed() {
    let secret = UdpSecret::random().unwrap();
    let other = UdpSecret::random().unwrap();
    let credential = issued(&secret, "seat");
    let handshake = ClientHandshake::new(&credential).unwrap();
    assert!(other.accept(handshake.hello()).is_none());
    for byte in 0..handshake.hello().len() {
        let mut damaged = handshake.hello().to_vec();
        damaged[byte] ^= 1;
        assert!(secret.accept(&damaged).is_none(), "byte {byte}");
    }
    let accepted = secret.accept(handshake.hello()).unwrap();
    let next = ClientHandshake::new(&credential).unwrap();
    assert!(next.finish(&accepted.welcome).is_none(), "old welcome");
    for byte in 0..accepted.welcome.len() {
        let mut damaged = accepted.welcome.clone();
        damaged[byte] ^= 1;
        assert!(handshake.finish(&damaged).is_none(), "byte {byte}");
    }
    // Knowing the ticket without its key is not enough.
    let text = secret.issue("seat").unwrap();
    let (ticket, _) = text.split_once('.').unwrap();
    let thief = Credential::parse(&format!("{ticket}.{}", "0".repeat(64))).unwrap();
    let forged = ClientHandshake::new(&thief).unwrap();
    assert!(secret.accept(forged.hello()).is_none());
}

#[test]
fn unusable_input_is_refused() {
    let secret = UdpSecret::random().unwrap();
    assert!(secret.issue("").is_none());
    assert!(secret.issue(&"t".repeat(201)).is_none());
    assert!(secret.issue(&"t".repeat(200)).is_some());
    for text in ["", ".", "zz.zz", "00.00", "é.é", "000.0000"] {
        assert!(Credential::parse(text).is_none(), "{text:?}");
    }
}

proptest! {
    #[test]
    fn arbitrary_packets_never_panic(mut packet in proptest::collection::vec(any::<u8>(), 0..400), kind in 12u8..15) {
        let secret = UdpSecret::random().unwrap();
        let credential = issued(&secret, "seat");
        let handshake = ClientHandshake::new(&credential).unwrap();
        let (mut client, _) = connect(&secret, &credential);
        if let Some(first) = packet.first_mut() {
            *first = kind;
        }
        prop_assert!(secret.accept(&packet).is_none());
        prop_assert!(handshake.finish(&packet).is_none());
        prop_assert!(client.open(&packet).is_none());
    }
}
