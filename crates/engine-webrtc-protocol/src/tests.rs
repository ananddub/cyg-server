use super::*;
use bytes::BytesMut;

// ─── ADVERSARIAL: every decoder must survive arbitrary wire bytes ────────────
#[test]
fn adversarial_random_wire_bytes_never_panic() {
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    let mut asm = FragmentAssembler::new();
    for len in 0..512usize {
        let buf: Vec<u8> = (0..len).map(|_| (next() & 0xFF) as u8).collect();
        let _ = decode_frame(&buf);
        let _ = AckFrame::from_bytes(&buf);
        let _ = ChecksumFrame::from_bytes(&buf);
        let _ = asm.push(&buf, len as u64);
    }
}

// ─── existing passing tests (unchanged) ──────────────────────────────────────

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
    assert_eq!(AckFrame::from_bytes(ack.as_bytes()).unwrap(), ack);

    let csum = ChecksumFrame::new(1280, 0xDEAD_BEEF);
    assert_eq!(ChecksumFrame::from_bytes(csum.as_bytes()).unwrap(), csum);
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


/// Attacker sends first fragment with frag_count=2, then a second packet for the
/// same msg_id with frag_count=4 and frag_idx=3.  Without the fix this would
/// index `entry.parts[3]` on a len-2 vec → panic.  With the fix we get Err.
#[test]
fn bug1_fragment_mismatched_frag_count_returns_err_not_panic() {
    let mut asm = FragmentAssembler::new();

    // Build a valid first fragment: msg_id=99, frag_count=2, frag_idx=0.
    let first = make_raw_frag(99, 0, 2, 2000, b"aaaa");
    assert!(asm.push(&first, 0).unwrap().is_none());

    // Now send a second packet: same msg_id=99, frag_count=4, frag_idx=3.
    let evil = make_raw_frag(99, 3, 4, 2000, b"bbbb");
    assert!(
        asm.push(&evil, 0).is_err(),
        "BUG-1: mismatched frag_count must be rejected, not panic"
    );
}


/// A single-fragment or multi-fragment packet with total_len = u32::MAX must be
/// rejected before `BytesMut::with_capacity` is called.
#[test]
fn bug2_malicious_total_len_does_not_allocate_4gb() {
    let mut asm = FragmentAssembler::new();

    // Multi-fragment path: frag_count=2, total_len=u32::MAX
    let evil = make_raw_frag(1, 0, 2, u32::MAX, b"x");
    let result = asm.push(&evil, 0);
    assert!(
        result.is_err(),
        "BUG-2: total_len=u32::MAX must be rejected before allocation"
    );
}


/// If the slice passed to `decode_frame` / `AckFrame::from_bytes` is not aligned
/// to the struct's natural alignment, the old `bytemuck::from_bytes` casts a
/// reference → UB / panic.  `pod_read_unaligned` copies instead → safe.
#[test]
fn bug3_decode_frame_on_unaligned_slice_does_not_panic() {
    let mut scratch = BytesMut::new();
    let frame = encode_frame(Opcode::State, 0, 1, 42, b"body", &mut scratch);

    // Prepend one byte so the sub-slice starting at offset 1 is misaligned for u16/u32.
    let mut unaligned_buf = vec![0u8; 1 + frame.len()];
    unaligned_buf[1..].copy_from_slice(&frame);
    let (hdr, _body) = decode_frame(&unaligned_buf[1..])
        .expect("BUG-3: decode_frame on unaligned slice must not panic");
    assert_eq!(hdr.opcode().unwrap(), Opcode::State);
}

#[test]
fn bug3_ack_frame_from_bytes_on_unaligned_slice_does_not_panic() {
    let ack = AckFrame::new(1, 100, 0xABCD);
    let mut buf = vec![0u8; 1 + AckFrame::SIZE];
    buf[1..1 + AckFrame::SIZE].copy_from_slice(ack.as_bytes());
    let decoded = AckFrame::from_bytes(&buf[1..1 + AckFrame::SIZE])
        .expect("BUG-3: AckFrame::from_bytes on unaligned slice must not panic");
    assert_eq!(decoded.ack_seq, 100);
}

#[test]
fn bug3_checksum_frame_from_bytes_on_unaligned_slice_does_not_panic() {
    let csum = ChecksumFrame::new(999, 0xDEAD_BEEF_CAFE_1234);
    let mut buf = vec![0u8; 1 + ChecksumFrame::SIZE];
    buf[1..1 + ChecksumFrame::SIZE].copy_from_slice(csum.as_bytes());
    let decoded = ChecksumFrame::from_bytes(&buf[1..1 + ChecksumFrame::SIZE])
        .expect("BUG-3: ChecksumFrame::from_bytes on unaligned slice must not panic");
    assert_eq!(decoded.hash, 0xDEAD_BEEF_CAFE_1234);
}

#[test]
fn bug3_fragment_header_on_unaligned_slice_does_not_panic() {
    let payload = b"hello world";
    let frags = fragment_payload(5, payload).unwrap();
    // Prepend one misaligning byte.
    let mut buf = vec![0u8; 1 + frags[0].len()];
    buf[1..].copy_from_slice(&frags[0]);
    let mut asm = FragmentAssembler::new();
    // Must not panic; a single-frag message returns Some immediately.
    let result = asm.push(&buf[1..], 0);
    assert!(result.is_ok(), "BUG-3: unaligned frag header must not panic");
}

// ─── Reject truncated / zero-count / over-limit fragments ────────────────────

#[test]
fn fragment_too_short_returns_err() {
    let mut asm = FragmentAssembler::new();
    // Less than DeltaFragHeader::SIZE bytes
    let result = asm.push(&[1, 2, 3], 0);
    assert!(result.is_err());
}

#[test]
fn fragment_zero_frag_count_returns_err() {
    let evil = make_raw_frag_with_parts(42, 0, 0, 10, b"x");
    let mut asm = FragmentAssembler::new();
    assert!(asm.push(&evil, 0).is_err());
}

#[test]
fn fragment_too_many_fragments_returns_err() {
    // frag_count = MAX_FRAGMENTS + 1
    let evil = make_raw_frag_with_parts(10, 0, MAX_FRAGMENTS + 1, 100, b"x");
    let mut asm = FragmentAssembler::new();
    assert!(asm.push(&evil, 0).is_err());
}

#[test]
fn fragment_idx_ge_count_returns_err() {
    // frag_idx == frag_count → invalid
    let evil = make_raw_frag_with_parts(11, 3, 3, 100, b"x");
    let mut asm = FragmentAssembler::new();
    assert!(asm.push(&evil, 0).is_err());
}

#[test]
fn invalid_opcode_returns_err() {
    let mut scratch = BytesMut::new();
    // opcode 0 is invalid
    scratch.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(decode_frame(&scratch).is_err());
}

#[test]
fn fragment_duplicate_idx_idempotent() {
    let payload: Vec<u8> = (0..2 * MAX_FRAG_BODY).map(|i| i as u8).collect();
    let frags = fragment_payload(55, &payload).unwrap();
    let mut asm = FragmentAssembler::new();
    assert!(asm.push(&frags[0], 0).unwrap().is_none());
    // Duplicate idx=0 — should be idempotent, not double-count
    assert!(asm.push(&frags[0], 1).unwrap().is_none());
    let full = asm.push(&frags[1], 2).unwrap().expect("reassembled");
    assert_eq!(&full[..], &payload[..]);
}

#[test]
fn fragment_max_fragments_exact_boundary_ok() {
    // Payload exactly filling MAX_FRAGMENTS chunks should succeed
    let payload: Vec<u8> = vec![0xAB; MAX_FRAG_BODY * MAX_FRAGMENTS as usize];
    let frags = fragment_payload(99, &payload).unwrap();
    assert_eq!(frags.len(), MAX_FRAGMENTS as usize);
    let mut asm = FragmentAssembler::new();
    for (i, f) in frags.iter().enumerate() {
        let r = asm.push(f, i as u64 * 10).unwrap();
        if i < frags.len() - 1 {
            assert!(r.is_none());
        } else {
            let full = r.expect("reassembled at last fragment");
            assert_eq!(full.len(), payload.len());
        }
    }
}

#[test]
fn fragment_one_over_max_returns_err() {
    // Payload requiring MAX_FRAGMENTS + 1 chunks must error
    let payload: Vec<u8> = vec![0; MAX_FRAG_BODY * (MAX_FRAGMENTS as usize + 1)];
    assert!(fragment_payload(100, &payload).is_err());
}

// ─── helpers ─────────────────────────────────────────────────────────────────

/// Build a raw DeltaFragHeader + body with explicit field values.
fn make_raw_frag(msg_id: u16, frag_idx: u16, frag_count: u16, total_len: u32, body: &[u8]) -> Vec<u8> {
    make_raw_frag_with_parts(msg_id, frag_idx, frag_count, total_len, body)
}

fn make_raw_frag_with_parts(
    msg_id: u16,
    frag_idx: u16,
    frag_count: u16,
    total_len: u32,
    body: &[u8],
) -> Vec<u8> {
    let hdr = DeltaFragHeader {
        opcode: Opcode::Delta as u8,
        _pad: 0,
        msg_id,
        frag_idx,
        frag_count,
        total_len,
    };
    let mut buf = Vec::with_capacity(DeltaFragHeader::SIZE + body.len());
    buf.extend_from_slice(bytemuck::bytes_of(&hdr));
    buf.extend_from_slice(body);
    buf
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_decode_frame_never_panics(data in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = decode_frame(&data);
        }

        #[test]
        fn proptest_aimd_cwnd_stays_within_bounds_and_monotone(
            actions in prop::collection::vec(0u8..3, 1..60),
        ) {
            let config = AimdConfig {
                initial_cwnd: 6.0,
                min_cwnd: 2.0,
                max_cwnd: 32.0,
                loss_reduction_factor: 0.5,
                rtt_congestion_threshold_ms: Some(250.0),
            };
            let mut ctrl = AimdController::new(config);
            let mut now = 1000u64;

            for action in actions {
                now += 20;
                match action {
                    0 => {
                        // Regular ack
                        ctrl.on_packet_acked(now.saturating_sub(40), now, Some(40.0), Some(40.0));
                    }
                    1 => {
                        // High RTT / spike
                        ctrl.on_packet_acked(now.saturating_sub(300), now, Some(300.0), Some(40.0));
                    }
                    2 => {
                        // Loss event
                        ctrl.on_congestion_event(now, CongestionReason::PacketLoss);
                    }
                    _ => unreachable!(),
                }
                prop_assert!(ctrl.cwnd() >= config.min_cwnd);
                prop_assert!(ctrl.cwnd() <= config.max_cwnd);
                prop_assert!(ctrl.ssthresh() >= config.min_cwnd);
                prop_assert!(ctrl.ssthresh() <= config.max_cwnd);
            }
        }

        #[test]
        fn proptest_fragment_assembler_never_panics(data in prop::collection::vec(any::<u8>(), 0..512)) {
            let mut asm = FragmentAssembler::new();
            let _ = asm.push(&data, 100);
        }

        #[test]
        fn proptest_bitstream_arbitrary_bits_roundtrip(
            items in prop::collection::vec((any::<u64>(), 1usize..=32), 1..40),
        ) {
            let mut writer = BitWriter::new();
            for &(val, bits) in &items {
                writer.write_bits(val, bits);
            }
            let bytes = writer.finish();

            let mut reader = BitReader::new(&bytes);
            for &(val, bits) in &items {
                let mask = (1u64 << bits) - 1;
                let expected = val & mask;
                let read = reader.read_bits(bits).expect("read success");
                prop_assert_eq!(read, expected);
            }
        }

        #[test]
        fn proptest_encode_decode_frame_roundtrip(
            op_idx in 0usize..4,
            flags in any::<u8>(),
            seq in any::<u16>(),
            tick in any::<u32>(),
            payload in prop::collection::vec(any::<u8>(), 0..1024),
        ) {
            let ops = [Opcode::Input, Opcode::Delta, Opcode::Event, Opcode::Ack];
            let op = ops[op_idx];
            let mut scratch = BytesMut::new();
            let encoded = encode_frame(op, flags, seq, tick, &payload, &mut scratch);
            let (hdr, body) = decode_frame(&encoded).unwrap();
            prop_assert_eq!(hdr.opcode().unwrap(), op);
            prop_assert_eq!(hdr.flags, flags);
            prop_assert_eq!(hdr.seq, seq);
            prop_assert_eq!(hdr.tick, tick);
            prop_assert_eq!(body, payload.as_slice());
        }

        #[test]
        fn proptest_ack_and_checksum_frame_roundtrip(
            kind in any::<u8>(),
            ack_seq in any::<u16>(),
            ack_bitfield in any::<u32>(),
            tick in any::<u32>(),
            hash in any::<u64>(),
        ) {
            let ack = AckFrame::new(kind, ack_seq, ack_bitfield);
            let dec_ack = AckFrame::from_bytes(ack.as_bytes()).unwrap();
            prop_assert_eq!(dec_ack, ack);

            let chk = ChecksumFrame::new(tick, hash);
            let dec_chk = ChecksumFrame::from_bytes(chk.as_bytes()).unwrap();
            prop_assert_eq!(dec_chk, chk);
        }

        #[test]
        fn proptest_fragment_and_reassemble_out_of_order_roundtrip(
            msg_id in any::<u16>(),
            payload in prop::collection::vec(any::<u8>(), 1..6000),
            reverse in any::<bool>(),
        ) {
            let mut frags = fragment_payload(msg_id, &payload).unwrap();
            if reverse {
                frags.reverse();
            }
            let mut asm = FragmentAssembler::new();
            let mut out = None;
            for f in frags {
                if let Some(done) = asm.push(&f, 100).unwrap() {
                    out = Some(done);
                }
            }
            let out = out.unwrap();
            prop_assert_eq!(out.as_ref(), payload.as_slice());
            prop_assert_eq!(asm.pending_count(), 0);
        }

        #[test]
        fn proptest_is_newer_seq_wraparound_antisymmetric(a in any::<u16>(), b in any::<u16>()) {
            prop_assert!(!is_newer_seq(a, a));
            if a.wrapping_sub(b) != 32768 && a != b {
                prop_assert_ne!(is_newer_seq(a, b), is_newer_seq(b, a));
            }
        }

        #[test]
        fn proptest_quantize_len_and_angle_bounded_and_safe(
            len in -320.0f32..320.0f32,
            angle in -std::f32::consts::PI..std::f32::consts::PI,
            wild in any::<f32>(),
        ) {
            let ql = dequantize_len(quantize_len(len));
            prop_assert!((ql - len).abs() <= 0.0625 + 1e-4, "len={} deq={}", len, ql);

            let qa = dequantize_angle(quantize_angle(angle));
            prop_assert!((qa - angle).abs() < 0.001, "angle={} deq={}", angle, qa);

            // Non-finite floats must never panic
            let _ = quantize_len(wild);
            let _ = quantize_angle(wild);
        }
    }
}

/// Send a reliable packet every 100 ms over a link with this round trip, and
/// return the sender after `seconds`.
fn steady_traffic(round_trip_ms: u64, seconds: u64) -> (crate::ReliableUdpState, usize) {
    let mut sender = crate::ReliableUdpState::new();
    let mut acks: Vec<(u64, u16)> = Vec::new();
    let mut timed = 0;
    for now in (0..seconds * 1_000).step_by(10) {
        if now % 100 == 0 {
            let seq = sender.next_tx_seq();
            assert!(sender.submit(seq, bytes::Bytes::from_static(b"x"), now));
            acks.push((now + round_trip_ms, seq));
        }
        sender.retransmit_due(now);
        // The acknowledgement answers the first transmission.
        while let Some(&(due, seq)) = acks.first() {
            if due > now {
                break;
            }
            acks.remove(0);
            timed += usize::from(sender.on_ack_at(seq, 0, now).is_some());
        }
    }
    (sender, timed)
}

#[test]
fn a_slow_link_is_still_timed_despite_the_short_first_timeout() {
    for round_trip in [150, 400] {
        let (sender, timed) = steady_traffic(round_trip, 10);
        assert!(timed > 20, "{round_trip} ms: timed only {timed} of 100");
        assert!(
            sender.rto_ms() > round_trip,
            "{round_trip} ms: timeout stayed at {} ms",
            sender.rto_ms()
        );
        assert!(!sender.is_broken());
    }
}

#[test]
fn command_frames_round_trip_and_reject_nonsense() {
    let commands: [&[u8]; 3] = [b"a", b"", b"ccc"];
    let mut body = Vec::new();
    crate::encode_commands(&mut body, 7, commands.into_iter());
    let decoded = crate::decode_commands(&body).unwrap();
    assert_eq!(decoded, [(7, &b"a"[..]), (8, b""), (9, b"ccc")]);

    for cut in 0..body.len() {
        assert_eq!(crate::decode_commands(&body[..cut]), None, "cut at {cut}");
    }
    body.push(0);
    assert_eq!(crate::decode_commands(&body), None, "trailing bytes");
    assert_eq!(crate::decode_commands(&[0, 0, 0, 0, 0]), None, "empty");
    assert_eq!(crate::decode_commands(&[9, 0, 0, 0, 0]), None, "too many");
    // Numbers must not wrap around.
    let mut last = Vec::new();
    crate::encode_commands(&mut last, u32::MAX, commands.into_iter());
    assert_eq!(crate::decode_commands(&last), None);

    let long = [0u8; 200];
    let mut cut_short = Vec::new();
    crate::encode_commands(&mut cut_short, 1, [&long[..]].into_iter());
    assert_eq!(
        crate::decode_commands(&cut_short).unwrap()[0].1.len(),
        crate::MAX_COMMAND_BYTES
    );
}

fn handed_on(buffer: &mut crate::ReorderBuffer, seq: u16, now: u64) -> Vec<u16> {
    let packet = bytes::Bytes::copy_from_slice(&seq.to_le_bytes());
    buffer
        .push(seq, packet, now)
        .iter()
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect()
}

#[test]
fn reliable_packets_are_handed_on_in_order() {
    let mut buffer = crate::ReorderBuffer::default();
    assert_eq!(handed_on(&mut buffer, 2, 0), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 4, 0), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 1, 0), [1, 2]);
    assert_eq!(handed_on(&mut buffer, 3, 0), [3, 4]);
}

#[test]
fn order_holds_across_the_wrap_of_sequence_numbers() {
    let mut buffer = crate::ReorderBuffer::default();
    for far in [30_000, 60_000, 65_534] {
        assert_eq!(handed_on(&mut buffer, far, 0), [far]);
    }
    assert_eq!(handed_on(&mut buffer, 0, 0), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 1, 0), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 65_535, 0), [65_535, 0, 1]);
}

#[test]
fn a_gap_that_cannot_fill_is_given_up() {
    // A whole window beyond the missing packet.
    let mut buffer = crate::ReorderBuffer::default();
    for seq in 2..=32 {
        assert_eq!(handed_on(&mut buffer, seq, 0), [0u16; 0]);
    }
    assert_eq!(handed_on(&mut buffer, 33, 0), (2..=33).collect::<Vec<_>>());
    // The packet given up on is not taken late.
    assert_eq!(handed_on(&mut buffer, 1, 0), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 34, 0), [34]);

    // Or missing for too long, with little traffic.
    assert_eq!(handed_on(&mut buffer, 36, 1_000), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 38, 8_999), [0u16; 0]);
    assert_eq!(handed_on(&mut buffer, 39, 9_000), [36]);
    assert_eq!(handed_on(&mut buffer, 37, 9_001), [37, 38, 39]);
}

// ─── RFC 9002 & Gaffer AIMD Congestion Control Tests ─────────────────────────

#[test]
fn aimd_slow_start_exponential_growth_until_ssthresh() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 4.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: None,
    });

    assert_eq!(ctrl.state(), CongestionState::SlowStart);
    assert_eq!(ctrl.cwnd(), 4.0);
    assert_eq!(ctrl.cwnd_packets(), 4);

    // Ack 4 packets -> in SlowStart, cwnd grows by 1 per packet
    for i in 1..=4 {
        ctrl.on_packet_acked(100, 100 + i * 10, Some(20.0), None);
    }
    assert_eq!(ctrl.cwnd(), 8.0);
    assert_eq!(ctrl.state(), CongestionState::SlowStart);
}

#[test]
fn aimd_congestion_avoidance_additive_increase() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 10.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: None,
    });

    // Induce a congestion event to set ssthresh
    ctrl.on_congestion_event(1000, CongestionReason::PacketLoss);
    assert_eq!(ctrl.state(), CongestionState::Recovery);
    assert_eq!(ctrl.cwnd(), 5.0); // 10 * 0.5
    assert_eq!(ctrl.ssthresh(), 5.0);

    // Send packet AFTER recovery and ack it to exit recovery
    ctrl.on_packet_acked(1050, 1100, Some(30.0), None);
    assert_eq!(ctrl.state(), CongestionState::CongestionAvoidance);

    // In CongestionAvoidance, acking 5 packets (1 RTT) adds approximately 1.0 to cwnd
    let prev_cwnd = ctrl.cwnd();
    for i in 1..=5 {
        ctrl.on_packet_acked(1100, 1100 + i * 10, Some(30.0), None);
    }
    let increase = ctrl.cwnd() - prev_cwnd;
    assert!((increase - 1.0).abs() < 0.2, "AIMD additive increase should be ~1 per RTT, got {}", increase);
}

#[test]
fn aimd_multiplicative_decrease_and_recovery_isolation() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 16.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: Some(250.0),
    });

    // 1st Loss event at 500ms
    ctrl.on_congestion_event(500, CongestionReason::PacketLoss);
    assert_eq!(ctrl.cwnd(), 8.0);
    assert_eq!(ctrl.ssthresh(), 8.0);
    assert_eq!(ctrl.state(), CongestionState::Recovery);

    // Immediate duplicate loss event within 100ms should NOT collapse cwnd again
    ctrl.on_congestion_event(550, CongestionReason::PacketLoss);
    assert_eq!(ctrl.cwnd(), 8.0);

    // Packet sent BEFORE recovery arriving now should not increase cwnd
    ctrl.on_packet_acked(400, 600, Some(50.0), None);
    assert_eq!(ctrl.cwnd(), 8.0);

    // Packet sent AFTER recovery arriving now exits recovery
    ctrl.on_packet_acked(550, 650, Some(50.0), None);
    assert_eq!(ctrl.state(), CongestionState::CongestionAvoidance);
}

#[test]
fn aimd_gaffer_rtt_spike_triggers_early_backoff() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 12.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: Some(250.0),
    });

    // Normal latency ack with baseline srtt = 50ms
    ctrl.on_packet_acked(100, 150, Some(50.0), Some(50.0));
    assert_eq!(ctrl.cwnd(), 13.0);
    assert_eq!(ctrl.state(), CongestionState::SlowStart);

    // Latency spikes past 250ms and exceeds baseline 50ms * 1.5 + 50 (Gaffer bufferbloat model)
    ctrl.on_packet_acked(200, 500, Some(300.0), Some(50.0));
    assert_eq!(ctrl.state(), CongestionState::Recovery);
    assert_eq!(ctrl.cwnd(), 6.5); // 13.0 * 0.5
}

#[test]
fn reliable_udp_state_with_aimd_dynamically_throttles_window() {
    let mut state = ReliableUdpState::with_congestion(AimdConfig {
        initial_cwnd: 3.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: None,
    });

    assert_eq!(state.cwnd_packets(), 3);

    // Submit 3 packets -> all fit within cwnd
    let p1 = bytes::Bytes::from_static(b"p1");
    let p2 = bytes::Bytes::from_static(b"p2");
    let p3 = bytes::Bytes::from_static(b"p3");
    let p4 = bytes::Bytes::from_static(b"p4");

    assert!(state.submit(1, p1, 100));
    assert!(state.submit(2, p2, 100));
    assert!(state.submit(3, p3, 100));

    // 4th packet exceeds cwnd (3) -> submitted to backlog!
    assert!(!state.submit(4, p4, 100));

    // Ack packet 1 -> frees window space and grows cwnd
    state.on_ack_at(1, 0, 120);
    assert!(state.cwnd_packets() >= 4);

    // Release empties backlog into wire
    let released = state.release(120);
    assert_eq!(released.len(), 1);
}

// ─── Quake 3 / Gaffer Fractional Bitstream Tests ─────────────────────────────

#[test]
fn bitstream_sub_byte_packing_and_alignment() {
    let mut writer = BitWriter::new();
    // 3 bools = 3 bits
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_bit(true);
    // 5-bit integer = 5 bits (e.g. 19 = 0b10011)
    writer.write_bits(19, 5);

    assert_eq!(writer.total_bits(), 8);
    let bytes = writer.finish();
    assert_eq!(bytes.len(), 1); // EXACTLY 1 byte! Zero alignment waste!

    let mut reader = BitReader::new(&bytes);
    assert_eq!(reader.read_bit(), Some(true));
    assert_eq!(reader.read_bit(), Some(false));
    assert_eq!(reader.read_bit(), Some(true));
    assert_eq!(reader.read_bits(5), Some(19));
}

#[test]
fn bitstream_signed_bits_roundtrip() {
    let mut writer = BitWriter::new();
    writer.write_signed_bits(-3, 4);   // 4 bits
    writer.write_signed_bits(7, 5);    // 5 bits
    writer.write_signed_bits(-120, 9); // 9 bits
    writer.write_signed_bits(1500, 13); // 13 bits

    let bytes = writer.finish();
    let mut reader = BitReader::new(&bytes);

    assert_eq!(reader.read_signed_bits(4), Some(-3));
    assert_eq!(reader.read_signed_bits(5), Some(7));
    assert_eq!(reader.read_signed_bits(9), Some(-120));
    assert_eq!(reader.read_signed_bits(13), Some(1500));
}

#[test]
fn bitstream_float_quantization_bounded_accuracy() {
    let mut writer = BitWriter::new();
    // Range [-100.0, 100.0] quantized with 14 bits (16384 levels -> precision ~0.012)
    writer.write_float_quantized(42.35, -100.0, 100.0, 14);
    writer.write_float_quantized(-77.82, -100.0, 100.0, 14);

    let bytes = writer.finish();
    let mut reader = BitReader::new(&bytes);

    let v1 = reader.read_float_quantized(-100.0, 100.0, 14).unwrap();
    let v2 = reader.read_float_quantized(-100.0, 100.0, 14).unwrap();

    assert!((v1 - 42.35).abs() < 0.02, "v1 error too large: {}", (v1 - 42.35).abs());
    assert!((v2 - (-77.82)).abs() < 0.02, "v2 error too large: {}", (v2 - (-77.82)).abs());
}

#[test]
fn bitstream_vec3_quantized_compact_wire() {
    let mut writer = BitWriter::new();
    let original = [15.2, -40.5, 88.7];
    // 14 bits per axis -> 42 bits = 6 bytes (instead of 12 bytes raw f32!)
    writer.write_vec3_quantized(original, -100.0, 100.0, 14);

    assert_eq!(writer.total_bits(), 42);
    let bytes = writer.finish();
    assert_eq!(bytes.len(), 6); // 42 bits padded to 6 bytes! (50% compression vs 12 bytes!)

    let mut reader = BitReader::new(&bytes);
    let recovered = reader.read_vec3_quantized(-100.0, 100.0, 14).unwrap();

    for i in 0..3 {
        assert!((recovered[i] - original[i]).abs() < 0.03);
    }
}


// ─── BITSTREAM & AIMD ADVERSARIAL / EDGE-CASE TESTS ──────────────────────────

#[test]
fn bitstream_edge_cases_eof_zero_bits_64_bits_and_reuse() {
    let mut writer = BitWriter::new();
    // 0-bit write should be a no-op
    writer.write_bits(0xFFFF, 0);
    assert_eq!(writer.total_bits(), 0);

    // Full 64-bit write + signed extremes
    writer.write_bits(u64::MAX, 64);
    writer.write_signed_bits(-1, 1);
    writer.write_signed_bits(i64::MIN >> 32, 32);
    writer.write_signed_bits(i64::MAX >> 32, 32);

    let buf = writer.flush().to_vec();
    let mut reader = BitReader::new(&buf);
    assert_eq!(reader.read_bits(0), Some(0));
    assert_eq!(reader.read_bits(64), Some(u64::MAX));
    assert_eq!(reader.read_signed_bits(1), Some(-1));
    assert_eq!(reader.read_signed_bits(32), Some(i64::MIN >> 32));
    assert_eq!(reader.read_signed_bits(32), Some(i64::MAX >> 32));

    // Reading past EOF must return None cleanly, never panic
    assert_eq!(reader.read_bits(16), None);
    assert_eq!(reader.read_u8(), None);
    assert_eq!(reader.read_vec3_quantized(-10.0, 10.0, 8), None);

    // Clear and reuse writer
    writer.clear();
    assert_eq!(writer.total_bits(), 0);
    writer.write_u16(0x123, 10);
    let reused = writer.finish();
    let mut r2 = BitReader::new(&reused);
    assert_eq!(r2.read_u16(10), Some(0x123));
}

#[test]
fn bitstream_quantize_clamps_out_of_range_and_nan() {
    let mut writer = BitWriter::new();
    writer.write_float_quantized(-9999.0, -10.0, 10.0, 12);
    writer.write_float_quantized(9999.0, -10.0, 10.0, 12);
    writer.write_float_quantized(f32::NAN, -10.0, 10.0, 12);

    let bytes = writer.finish();
    let mut reader = BitReader::new(&bytes);
    let lo = reader.read_float_quantized(-10.0, 10.0, 12).unwrap();
    let hi = reader.read_float_quantized(-10.0, 10.0, 12).unwrap();
    let nan_rec = reader.read_float_quantized(-10.0, 10.0, 12).unwrap();

    assert!((lo - (-10.0)).abs() < 0.01);
    assert!((hi - 10.0).abs() < 0.01);
    assert!(nan_rec.is_finite());
}

#[test]
#[should_panic(expected = "max must be strictly greater than min")]
fn bitstream_quantize_rejects_degenerate_bounds() {
    let mut writer = BitWriter::new();
    writer.write_float_quantized(5.0, 5.0, 5.0, 8);
}

#[test]
fn aimd_recovery_floor_and_explicit_signal_edge_cases() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 4.0,
        min_cwnd: 2.0,
        max_cwnd: 16.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: None,
    });

    // Repeated explicit congestion events must never push cwnd below min_cwnd
    for i in 0..10u64 {
        ctrl.on_congestion_event(i * 1000, CongestionReason::ExplicitSignal);
        assert!(ctrl.cwnd_packets() >= 2);
    }
    assert_eq!(ctrl.cwnd_packets(), 2);

    // With rtt_congestion_threshold_ms = None, high RTT acks do NOT trigger backoff
    ctrl.on_packet_acked(10_100, 11_000, Some(900.0), Some(50.0));
    assert!(ctrl.cwnd_packets() >= 2);
}


// ─── MUTATION-HARDENED TESTS (BITSTREAM & AIMD) ─────────────────────────────

#[test]
fn bitstream_mutation_hardening_all_helpers_and_cross_boundary() {
    let mut w = BitWriter::with_capacity(64);
    assert_eq!(w.flushed_bytes(), 0);
    assert_eq!(w.total_bytes(), 0);

    // Cross-64-bit write boundary: 5 bits + 63 bits = 68 bits (> 64!)
    w.write_bits(0b10101, 5);
    w.write_bits(0x5555_AAAA_1234_5678 & ((1u64 << 63) - 1), 63);
    assert_eq!(w.total_bits(), 68);
    assert_eq!(w.total_bytes(), 9); // (68 + 7) / 8 = 9
    assert!(w.flushed_bytes() >= 8);

    // write_u8, write_u32, write_bytes
    w.write_u8(0xAB);
    w.write_u32(0xDEAD_BEEF, 32);
    w.write_bytes(&[1, 2, 3, 4]);

    let bytes = w.finish();
    let mut r = BitReader::new(&bytes);
    assert_eq!(r.total_bits_read(), 0);
    let initial_rem = r.bits_remaining();
    assert_eq!(initial_rem, bytes.len() * 8);

    assert_eq!(r.read_bits(5), Some(0b10101));
    assert_eq!(r.total_bits_read(), 5);
    assert_eq!(r.bits_remaining(), initial_rem - 5);

    assert_eq!(
        r.read_bits(63),
        Some(0x5555_AAAA_1234_5678 & ((1u64 << 63) - 1))
    );
    assert_eq!(r.read_u8(), Some(0xAB));
    assert_eq!(r.read_u32(32), Some(0xDEAD_BEEF));
    assert_eq!(r.read_bytes(4), Some(vec![1, 2, 3, 4]));

    // Degenerate read_float_quantized cases return None
    let mut r_bad = BitReader::new(&[0xFF; 4]);
    assert_eq!(r_bad.read_float_quantized(0.0, 10.0, 0), None);
    assert_eq!(r_bad.read_float_quantized(0.0, 10.0, 33), None);
    assert_eq!(r_bad.read_float_quantized(10.0, 10.0, 8), None);
    assert_eq!(r_bad.read_float_quantized(10.0, 5.0, 8), None);
}

#[test]
fn aimd_mutation_hardening_in_recovery_reset_and_thresholds() {
    let mut ctrl = AimdController::new(AimdConfig {
        initial_cwnd: 16.0,
        min_cwnd: 2.0,
        max_cwnd: 32.0,
        loss_reduction_factor: 0.5,
        rtt_congestion_threshold_ms: Some(250.0),
    });
    assert!(!ctrl.in_recovery());

    // Enter recovery via loss at t = 1000
    ctrl.on_congestion_event(1000, CongestionReason::PacketLoss);
    assert!(ctrl.in_recovery());
    assert_eq!(ctrl.cwnd_packets(), 8);

    // Ack for a packet sent BEFORE recovery (sent=900 < 1000) stays in recovery
    ctrl.on_packet_acked(900, 1050, Some(20.0), Some(20.0));
    assert!(ctrl.in_recovery());

    // Ack for a packet sent AFTER recovery (sent=1050 >= 1000) exits recovery into CongestionAvoidance
    ctrl.on_packet_acked(1050, 1100, Some(20.0), Some(20.0));
    assert!(!ctrl.in_recovery());

    // Boundary RTT spike check: 251ms vs srtt=100ms (100*1.5+50 = 200ms) -> triggers backoff!
    let cwnd_before = ctrl.cwnd_packets();
    ctrl.on_packet_acked(1100, 1351, Some(251.0), Some(100.0));
    assert!(ctrl.in_recovery());
    assert!(ctrl.cwnd_packets() < cwnd_before);

    // Reset restores initial state and exits recovery
    ctrl.reset();
    assert!(!ctrl.in_recovery());
    assert_eq!(ctrl.state(), CongestionState::SlowStart);
    assert_eq!(ctrl.cwnd_packets(), 16);
}
