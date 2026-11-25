use super::*;
use bytes::BytesMut;

#[test]
fn frame_header_ack_and_checksum_zero_copy() {
    let mut scratch = BytesMut::new();
    let frame = encode_frame(Opcode::Input, 0b10, 42, 1280, b"payload", &mut scratch);

    let (hdr, body) = decode_frame(&frame).unwrap();
    assert_eq!(hdr.opcode().unwrap(), Opcode::Input);
    assert_eq!(hdr.flags, 0b10);
    assert_eq!(hdr.seq, 42);
    assert_eq!(hdr.tick, 1280);
    assert_eq!(body, b"payload");

    let ack = AckFrame::new(1, 500, 0xABCD_0001);
    assert_eq!(AckFrame::from_bytes(ack.as_bytes()).unwrap(), &ack);

    let csum = ChecksumFrame::new(1280, 0xDEAD_BEEF);
    assert_eq!(ChecksumFrame::from_bytes(csum.as_bytes()).unwrap(), &csum);
}

#[test]
fn seq_wraparound_is_newer() {
    assert!(is_newer_seq(2, 1));
    assert!(!is_newer_seq(1, 2));
    assert!(!is_newer_seq(5, 5));
    // Wraparound near u16::MAX
    assert!(is_newer_seq(2, u16::MAX - 1));
    assert!(!is_newer_seq(u16::MAX - 1, 2));
}

#[test]
fn fragment_and_reassemble_large_payload_and_ttl_expiry() {
    // 3,000 bytes -> splits into 3 MTU-safe (<= 1200B) fragments
    let payload: Vec<u8> = (0..3_000).map(|i| (i % 251) as u8).collect();
    let frags = fragment_payload(7, &payload).unwrap();
    assert_eq!(frags.len(), 3);
    for f in &frags {
        assert!(f.len() <= MAX_FRAME);
    }

    let mut asm = FragmentAssembler::new();
    // Deliver out of order: 2, 0, then 1
    assert!(asm.push(&frags[2], 100).unwrap().is_none());
    assert!(asm.push(&frags[0], 110).unwrap().is_none());
    let full = asm.push(&frags[1], 120).unwrap().expect("reassembled");
    assert_eq!(&full[..], &payload[..]);
    assert_eq!(asm.pending_count(), 0);

    // Partial message expires after FRAGMENT_TTL_MS
    assert!(asm.push(&frags[0], 1_000).unwrap().is_none());
    assert_eq!(asm.pending_count(), 1);
    asm.prune_expired(1_000 + FRAGMENT_TTL_MS + 1);
    assert_eq!(asm.pending_count(), 0);
}

#[test]
fn quantize_len_and_angle_roundtrip() {
    let q_len = quantize_len(123.5);
    assert!((dequantize_len(q_len) - 123.5).abs() < 0.1);

    let q_ang = quantize_angle(std::f32::consts::FRAC_PI_2);
    assert!((dequantize_angle(q_ang) - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
}
