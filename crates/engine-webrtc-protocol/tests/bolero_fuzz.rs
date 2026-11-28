//! Bolero fuzzing & property harnesses for `engine-webrtc-protocol` untrusted wire boundaries.
//!
//! Runs automatically under `cargo test -p engine-webrtc-protocol --test bolero_fuzz`
//! and can be driven by libFuzzer/AFL/Kani via `cargo bolero test`.

use bytes::Bytes;
use engine_webrtc_protocol::{
    AimdConfig, AimdController, BitReader, BitWriter, CongestionReason, FragmentAssembler,
    ReliableUdpState, decode_ack, decode_close, decode_commands, decode_frame,
};

#[test]
fn fuzz_decode_frame_and_control_frames() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let _ = decode_frame(bytes);
        let _ = decode_ack(bytes);
        let _ = decode_close(bytes);
        let _ = decode_commands(bytes);
    });
}

#[test]
fn fuzz_bitstream_reader_arbitrary_bytes() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let mut reader = BitReader::new(bytes);
        for &b in bytes.iter().take(32) {
            let bits = (b % 64) as usize + 1;
            let _ = reader.read_bits(bits);
            let _ = reader.read_signed_bits((b % 32) as usize + 1);
            let _ = reader.read_float_quantized(-100.0, 100.0, (b % 16) as usize + 1);
        }
        let _ = reader.read_vec3_quantized(-1000.0, 1000.0, 14);
    });
}

#[test]
fn fuzz_bitstream_roundtrip_arbitrary_widths() {
    bolero::check!()
        .with_type::<Vec<(u64, u8)>>()
        .for_each(|items| {
            let mut writer = BitWriter::new();
            let mut expected = Vec::new();
            for &(val, raw_bits) in items.iter().take(32) {
                let bits = (raw_bits % 64) as usize + 1;
                let mask = if bits == 64 {
                    u64::MAX
                } else {
                    (1u64 << bits) - 1
                };
                let masked = val & mask;
                writer.write_bits(masked, bits);
                expected.push((masked, bits));
            }
            let bytes = writer.finish();
            let mut reader = BitReader::new(&bytes);
            for (exp_val, bits) in expected {
                assert_eq!(reader.read_bits(bits), Some(exp_val));
            }
        });
}

#[test]
fn fuzz_fragment_assembler_arbitrary_frames() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let mut asm = FragmentAssembler::new();
        for (idx, chunk) in bytes.chunks(32).enumerate() {
            let _ = asm.push(chunk, idx as u64 * 10);
        }
    });
}

#[test]
fn fuzz_aimd_controller_invariants() {
    bolero::check!()
        .with_type::<Vec<(u8, u16, u16)>>()
        .for_each(|events| {
            let mut ctrl = AimdController::new(AimdConfig {
                initial_cwnd: 4.0,
                min_cwnd: 2.0,
                max_cwnd: 32.0,
                loss_reduction_factor: 0.5,
                rtt_congestion_threshold_ms: Some(250.0),
            });
            let mut now_ms = 100u64;
            for &(kind, dt, rtt) in events.iter().take(64) {
                now_ms = now_ms.saturating_add((dt % 500) as u64);
                match kind % 3 {
                    0 => ctrl.on_packet_acked(
                        now_ms.saturating_sub((rtt % 400) as u64),
                        now_ms,
                        Some((rtt % 500) as f64),
                        Some(50.0),
                    ),
                    1 => ctrl.on_congestion_event(now_ms, CongestionReason::PacketLoss),
                    _ => ctrl.on_congestion_event(now_ms, CongestionReason::RttSpike),
                }
                let cwnd = ctrl.cwnd_packets();
                assert!((2..=32).contains(&cwnd), "cwnd out of bounds: {cwnd}");
            }
        });
}

#[test]
fn fuzz_reliable_udp_state_never_panics() {
    bolero::check!()
        .with_type::<Vec<(u8, u16, u16)>>()
        .for_each(|ops| {
            let mut state = ReliableUdpState::new();
            let mut now_ms = 0u64;
            let mut seq = 0u16;
            for &(op, arg1, arg2) in ops.iter().take(64) {
                now_ms = now_ms.saturating_add((arg2 % 200) as u64);
                match op % 4 {
                    0 => {
                        if state.submit(seq, Bytes::from_static(b"ping"), now_ms) {
                            seq = seq.wrapping_add(1);
                        }
                    }
                    1 => state.on_ack(arg1, arg2 as u32),
                    2 => {
                        let _ = state.collect_retransmits(now_ms, 50, 10);
                    }
                    _ => {
                        let _ = state.on_receive(arg1);
                    }
                }
            }
        });
}
