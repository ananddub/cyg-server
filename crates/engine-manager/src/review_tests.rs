//! Seat token and reservation rules.

use crate::{ManagerError, RoomRegistry, is_valid_room_name};

#[test]
fn seat_tokens_are_128_bit_random() {
    let reg = RoomRegistry::new(1);
    reg.create_room("r", "default", 200, false, 0).unwrap();
    // Identical time and consecutive requests must still differ in about half the bits.
    let tokens: Vec<u128> = (0..100)
        .map(|_| {
            let ticket = reg.reserve_seat_ticket("r", 0, 1_000).unwrap();
            let hex = ticket.token.strip_prefix("seat-").unwrap();
            assert_eq!(hex.len(), 32);
            u128::from_str_radix(hex, 16).unwrap()
        })
        .collect();
    let differing: u32 = tokens.windows(2).map(|w| (w[0] ^ w[1]).count_ones()).sum();
    let mean = differing / 99;
    assert!((50..=78).contains(&mean), "mean differing bits: {mean}");
}

#[test]
fn walk_ins_cannot_take_or_bypass_a_reservation() {
    let reg = RoomRegistry::new(1);
    reg.create_room("r", "default", 2, false, 0).unwrap();
    let ticket = reg.reserve_seat_ticket("r", 0, 10_000).unwrap();
    reg.join_peer("r", 1).unwrap();
    assert_eq!(
        reg.join_peer("r", 2),
        Err(ManagerError::RoomFull("r".into()))
    );
    assert_eq!(reg.claim_seat_ticket(&ticket.token, 3).unwrap(), "r");
    reg.join_reserved("r", 4).unwrap();
    let meta = reg.get("r").unwrap();
    assert_eq!((meta.connected, meta.reserved_seats), (2, 0));
}

#[test]
fn locked_room_admits_only_ticket_holders() {
    let reg = RoomRegistry::new(1);
    reg.create_room("r", "default", 4, false, 0).unwrap();
    let ticket = reg.reserve_seat_ticket("r", 0, 10_000).unwrap();
    reg.set_locked("r", true);
    assert!(reg.join_peer("r", 1).is_err());
    reg.claim_seat_ticket(&ticket.token, 2).unwrap();
    reg.join_reserved("r", 3).unwrap();
}

#[test]
fn expired_claims_release_the_seat_and_sessions_are_single_use() {
    let reg = RoomRegistry::new(1);
    reg.create_room("r", "default", 1, false, 0).unwrap();
    let ticket = reg.reserve_seat_ticket("r", 0, 1_000).unwrap();
    assert!(reg.claim_seat_ticket(&ticket.token, 5_000).is_err());
    assert_eq!(reg.get("r").unwrap().reserved_seats, 0);

    reg.hold_session("token".into(), "r", 100);
    assert_eq!(reg.claim_held_session("token", 50).unwrap(), "r");
    assert!(reg.claim_held_session("token", 50).is_none());
    reg.hold_session("late".into(), "r", 100);
    assert!(reg.claim_held_session("late", 101).is_none());
}

#[test]
fn room_names_from_clients_are_restricted() {
    assert!(is_valid_room_name("arena_1.eu:2-x"));
    for bad in ["", "a b", "a/b", "ü", &"x".repeat(65)] {
        assert!(!is_valid_room_name(bad), "{bad:?}");
    }
}
