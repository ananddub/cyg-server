//! Outgoing frame layout, round-tripped through the shared header type.

use proptest::prelude::*;

use crate::core::{ClientEvent, ClientState, OPCODE_INPUT, OPCODE_JOIN, OPCODE_PING, TAG_MESSAGE};

fn header(frame: &[u8]) -> (u8, u8, u16, u32) {
    (
        frame[0],
        frame[1],
        u16::from_le_bytes([frame[2], frame[3]]),
        u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]),
    )
}

#[test]
fn header_layout_is_little_endian() {
    let f = ClientState::encode_frame(7, 3, 0x0102, 0x0A0B0C0D, &[9]);
    assert_eq!(&f[..], &[7, 3, 0x02, 0x01, 0x0D, 0x0C, 0x0B, 0x0A, 9]);
}

#[test]
fn empty_payload_is_header_only() {
    assert_eq!(ClientState::encode_frame(1, 0, 0, 0, &[]).len(), 8);
}

#[test]
fn message_layout_and_length_prefix() {
    let mut c = ClientState::new();
    let f = c.encode_message("hi", &[1, 2, 3]);
    assert_eq!(header(&f).0, OPCODE_INPUT);
    assert_eq!(&f[8..], &[TAG_MESSAGE, 2, 0, b'h', b'i', 1, 2, 3]);
}

#[test]
fn message_kind_is_capped_at_u16() {
    let mut c = ClientState::new();
    let kind = "k".repeat(70_000);
    let f = c.encode_message(&kind, &[]);
    assert_eq!(&f[9..11], &[0xFF, 0xFF]);
    assert_eq!(f.len(), 8 + 1 + 2 + 65_535);
}

#[test]
fn ping_carries_nonce_le() {
    let mut c = ClientState::new();
    let f = c.encode_ping(0xAABBCCDD);
    assert_eq!(header(&f).0, OPCODE_PING);
    assert_eq!(&f[8..], &[0xDD, 0xCC, 0xBB, 0xAA]);
}

#[test]
#[cfg_attr(miri, ignore = "70k-iteration wrap loop is too slow under miri")]
fn unreliable_seq_never_zero_after_wrap() {
    let mut c = ClientState::new();
    for _ in 0..70_000 {
        assert_ne!(header(&c.encode_voice(&[])).2, 0);
    }
}

#[test]
fn reliable_frames_use_dense_own_sequence() {
    let mut c = ClientState::new();
    let a = header(&c.encode_input(true, 1, &[]));
    let b = header(&c.encode_input(true, 2, &[]));
    assert_eq!(b.2, a.2.wrapping_add(1));
    assert_eq!(a.1, 1);
}

#[test]
fn leave_and_join_are_reliable() {
    let mut c = ClientState::new();
    assert_eq!(header(&c.encode_leave()).1 & 1, 1);
    let j = c.encode_join("tok");
    assert_eq!(header(&j).0, OPCODE_JOIN);
    assert_eq!(&j[8..], b"tok");
}

#[test]
fn reset_state_leaves_no_stale_events() {
    let mut c = ClientState::new();
    c.reset_state();
    assert!(!matches!(c.pop_event(), Some(ClientEvent::Dropped { .. })));
}

proptest! {
    #[test]
    fn frame_round_trips(op in any::<u8>(), fl in any::<u8>(), seq in any::<u16>(),
                         tick in any::<u32>(), p in proptest::collection::vec(any::<u8>(), 0..300)) {
        let f = ClientState::encode_frame(op, fl, seq, tick, &p);
        prop_assert_eq!(header(&f), (op, fl, seq, tick));
        prop_assert_eq!(&f[8..], &p[..]);
    }

    #[test]
    fn message_never_panics(kind in ".{0,64}", p in proptest::collection::vec(any::<u8>(), 0..64)) {
        let mut c = ClientState::new();
        let f = c.encode_message(&kind, &p);
        let n = u16::from_le_bytes([f[9], f[10]]) as usize;
        prop_assert_eq!(n, kind.len().min(65_535));
        prop_assert_eq!(f.len(), 11 + n + p.len());
    }
}

#[test]
fn bolero_decode_arbitrary_never_panics() {
    bolero::check!().for_each(|data: &[u8]| {
        let mut c = ClientState::new();
        c.feed_packet(data);
        while c.pop_event().is_some() {}
    });
}
