//! Roundtrip, malformed-input and fuzz coverage for the `cyg-wire`-backed codecs
//! (commands, auth error, close, ack, frames, fragments).

use bytes::BytesMut;
use engine_webrtc_protocol::state::{decode_auth_error, encode_auth_error, tag};
use engine_webrtc_protocol::{
    AckFrame, FragmentAssembler, MAX_COMMAND_BYTES, MAX_COMMANDS_PER_FRAME, Opcode, decode_ack,
    decode_close, decode_commands, decode_frame, encode_ack, encode_close, encode_commands,
    encode_frame, fragment_payload,
};
use proptest::prelude::*;

fn commands_body(first: u32, cmds: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_commands(&mut out, first, cmds.iter().map(|c| c.as_slice()));
    out
}

#[test]
fn commands_wire_layout_is_count_first_then_length_prefixed() {
    let body = commands_body(0x0102_0304, &[vec![9, 8], vec![]]);
    assert_eq!(body, [2, 4, 3, 2, 1, 2, 9, 8, 0]);
    assert_eq!(
        decode_commands(&body).unwrap(),
        vec![(0x0102_0304, &[9u8, 8][..]), (0x0102_0305, &[][..])]
    );
}

#[test]
fn commands_reject_malformed_bodies() {
    assert!(decode_commands(&[]).is_none());
    assert!(decode_commands(&[0, 0, 0, 0, 0]).is_none(), "zero count");
    assert!(decode_commands(&[(MAX_COMMANDS_PER_FRAME + 1) as u8, 0, 0, 0, 0]).is_none());
    assert!(decode_commands(&[1, 0, 0]).is_none(), "truncated number");
    assert!(decode_commands(&[1, 0, 0, 0, 0, 5, 1]).is_none(), "truncated command");
    assert!(decode_commands(&[1, 0, 0, 0, 0, 0, 0xFF]).is_none(), "trailing bytes");
    let mut over = vec![1, 0, 0, 0, 0, (MAX_COMMAND_BYTES + 1) as u8];
    over.extend(std::iter::repeat_n(0, MAX_COMMAND_BYTES + 1));
    assert!(decode_commands(&over).is_none(), "oversized command");
    // The numbers would overflow u32.
    assert!(decode_commands(&[2, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0]).is_none());
}

#[test]
fn commands_encoder_clamps_to_limits() {
    let many: Vec<Vec<u8>> = (0..MAX_COMMANDS_PER_FRAME + 3)
        .map(|_| vec![1u8; MAX_COMMAND_BYTES + 5])
        .collect();
    let decoded = decode_commands(&commands_body(7, &many)).map(|v| v.len());
    assert_eq!(decoded, Some(MAX_COMMANDS_PER_FRAME));
}

#[test]
fn auth_error_roundtrip_and_malformed() {
    let enc = encode_auth_error(-42, "nope é");
    assert_eq!(enc[0], tag::AUTH_ERROR);
    assert_eq!(decode_auth_error(&enc), Some((-42, "nope é".to_string())));
    assert_eq!(decode_auth_error(&[]), None);
    assert_eq!(decode_auth_error(&[tag::STATE, 0, 0, 0, 0, 0, 0]), None);
    assert_eq!(decode_auth_error(&enc[..enc.len() - 1]), None, "truncated reason");
    assert_eq!(decode_auth_error(&enc[..6]), None, "truncated length");
}

#[test]
fn auth_error_truncates_on_char_boundary() {
    let long = "é".repeat(5000); // 10000 bytes, cap is 4096
    let (code, msg) = decode_auth_error(&encode_auth_error(1, &long)).unwrap();
    assert_eq!(code, 1);
    assert_eq!(msg.len(), 4096);
    assert!(msg.chars().all(|c| c == 'é'));
}

#[test]
fn close_and_ack_packets_reject_wrong_opcode_and_truncation() {
    let mut scratch = BytesMut::new();
    let close = encode_close(1008, &mut scratch);
    assert_eq!(decode_close(&close), Some(1008));
    assert_eq!(decode_close(&close[..close.len() - 1]), None);
    let ack = encode_ack(&AckFrame::new(0, 77, 0xF0F0), &mut scratch);
    assert_eq!(decode_close(&ack), None);
    assert_eq!(decode_ack(&close), None);
    assert_eq!(decode_ack(&ack[..ack.len() - 1]), None);
    assert_eq!(decode_ack(&ack).unwrap().ack_bitfield, 0xF0F0);
}

proptest! {
    #[test]
    fn commands_roundtrip(
        first in 0u32..u32::MAX - 64,
        cmds in prop::collection::vec(
            prop::collection::vec(any::<u8>(), 0..=MAX_COMMAND_BYTES),
            1..=MAX_COMMANDS_PER_FRAME,
        ),
    ) {
        let body = commands_body(first, &cmds);
        let decoded = decode_commands(&body).expect("valid body");
        prop_assert_eq!(decoded.len(), cmds.len());
        for (i, (n, c)) in decoded.iter().enumerate() {
            prop_assert_eq!(*n, first + i as u32);
            prop_assert_eq!(*c, cmds[i].as_slice());
        }
    }

    #[test]
    fn auth_error_roundtrip_any_string(code in any::<i32>(), msg in ".{0,200}") {
        prop_assert_eq!(decode_auth_error(&encode_auth_error(code, &msg)), Some((code, msg)));
    }

    #[test]
    fn close_roundtrip(code in any::<u16>()) {
        let mut s = BytesMut::new();
        prop_assert_eq!(decode_close(&encode_close(code, &mut s)), Some(code));
    }

    #[test]
    fn ack_roundtrip(kind in any::<u8>(), seq in any::<u16>(), bits in any::<u32>()) {
        let mut s = BytesMut::new();
        let ack = AckFrame::new(kind, seq, bits);
        prop_assert_eq!(decode_ack(&encode_ack(&ack, &mut s)), Some(ack));
    }

    #[test]
    fn frame_roundtrip(
        flags in any::<u8>(), seq in any::<u16>(), tick in any::<u32>(),
        payload in prop::collection::vec(any::<u8>(), 0..300),
    ) {
        let mut s = BytesMut::new();
        let f = encode_frame(Opcode::Input, flags, seq, tick, &payload, &mut s);
        let (h, body) = decode_frame(&f).unwrap();
        prop_assert_eq!((h.flags, h.seq, h.tick), (flags, seq, tick));
        prop_assert_eq!(body, payload.as_slice());
    }

    #[test]
    fn fragments_reassemble_in_any_order(
        msg_id in any::<u16>(),
        payload in prop::collection::vec(any::<u8>(), 0..6000),
        seed in any::<u64>(),
    ) {
        let mut frags = fragment_payload(msg_id, &payload).unwrap();
        // Deterministic shuffle.
        let mut x = seed | 1;
        for i in (1..frags.len()).rev() {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            frags.swap(i, (x % (i as u64 + 1)) as usize);
        }
        let mut asm = FragmentAssembler::new();
        let mut done = None;
        for f in &frags {
            if let Some(full) = asm.push(f, 0).unwrap() { done = Some(full); }
        }
        prop_assert_eq!(done.as_deref(), Some(payload.as_slice()));
        prop_assert_eq!(asm.pending_count(), 0);
    }

    #[test]
    fn decoders_never_panic_on_mutated_valid_packets(
        cmds in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..8), 1..4),
        flip in any::<usize>(), cut in any::<usize>(),
    ) {
        let mut body = commands_body(1, &cmds);
        let i = flip % body.len();
        body[i] ^= 0xFF;
        body.truncate(cut % (body.len() + 1));
        let _ = decode_commands(&body);
        let _ = decode_auth_error(&body);
        let _ = decode_close(&body);
        let _ = decode_ack(&body);
    }
}

#[test]
fn fuzz_state_and_command_decoders() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let _ = decode_auth_error(bytes);
        if let Some(cmds) = decode_commands(bytes) {
            // A body that decodes must re-encode to the identical bytes.
            let mut out = Vec::new();
            encode_commands(&mut out, cmds[0].0, cmds.iter().map(|c| c.1));
            assert_eq!(out, bytes);
        }
    });
}

#[test]
fn fuzz_auth_error_roundtrip() {
    bolero::check!().with_type::<(i32, String)>().for_each(|(code, msg)| {
        let (c, m) = decode_auth_error(&encode_auth_error(*code, msg)).unwrap();
        assert_eq!(c, *code);
        assert!(msg.starts_with(&m));
    });
}
