//! Benchmarks for the `engine-webrtc-protocol` crate (group
//! `engine_webrtc_protocol`): DataChannel framing, fractional bit-packing,
//! command batching, AIMD congestion control, reliable ARQ, MTU
//! fragmentation, and the `secure` ChaCha20-Poly1305 UDP handshake (all
//! in-process — no sockets are opened).
//!
//! Benched (every public method individually):
//! - frames: `encode_frame`, `decode_frame`, `FrameHeader::{new, opcode,
//!   frame_flags}`, `Opcode::try_from`, `FrameFlags::{empty, all}`,
//!   `AckFrame::{new, as_bytes, from_bytes}`, `ChecksumFrame::{new, as_bytes,
//!   from_bytes}`, `is_newer_seq`
//! - fragment: `fragment_payload`, `fragment_frames`,
//!   `FragmentAssembler::{push, prune_expired, pending_count}`
//! - command: `encode_commands`, `decode_commands`
//! - bitstream: `BitWriter::{new, with_capacity, write_bit, write_bits,
//!   write_signed_bits, write_u8, write_u16, write_u32, write_bytes,
//!   write_float_quantized, write_vec3_quantized, flush, finish, clear,
//!   total_bits, flushed_bytes, total_bytes}`, `BitReader::{new, read_bit,
//!   read_bits, read_signed_bits, read_u8, read_u16, read_u32, read_bytes,
//!   read_float_quantized, read_vec3_quantized, total_bits_read,
//!   bits_remaining}`
//! - congestion: `AimdController::{new, cwnd, cwnd_packets, ssthresh, state,
//!   in_recovery, on_packet_acked, on_congestion_event, reset}`
//! - reliable: `encode_ack`, `decode_ack`, `encode_close`, `decode_close`,
//!   `is_clock_nonce`, `ReliableUdpState::{new, with_congestion, rto_ms,
//!   srtt_ms, rttvar_ms, is_broken, next_tx_seq, submit, release, track_sent,
//!   on_ack, on_ack_at, collect_retransmits, retransmit_due, congestion,
//!   congestion_mut, cwnd, cwnd_packets, ssthresh, congestion_state,
//!   on_receive, in_flight_count, backlog_count}`, `ReorderBuffer::push`
//!   (in-order, out-of-order, and gap-timeout shapes)
//! - secure (feature `secure`): `UdpSecret::{random, issue, accept}`,
//!   `Credential::parse`, `ClientHandshake::{new, hello, finish}`,
//!   `SecureLink::{seal, open}`
//!
//! Skipped: pure constants (`MAX_COMMAND_BYTES`, `MAX_COMMANDS_PER_FRAME`,
//! `MAX_FRAME`, `SEND_WINDOW`, `CLOCK_NONCE`, `HEARTBEAT_NONCE`,
//! `DEFAULT_MAX_RETRIES`, `MAX_FRAG_BODY`, `MAX_MESSAGE`,
//! `DeltaFragHeader::SIZE`, `FRAGMENT_TTL_MS`, `MAX_PENDING_MESSAGES`,
//! `SECURE_*`, quantize scales) and the data-only `ProtocolError` enum.
//! Mutating state machines (`on_packet_acked`, `submit`, `on_ack`,
//! `ReorderBuffer::push`, `SecureLink::open`, ...) are benched via
//! `iter_batched` with fresh/cloned state per iteration so every measurement
//! starts from a steady state.

use bytes::{Bytes, BytesMut};
use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use engine_webrtc_protocol::{
    AckFrame, AimdConfig, AimdController, BitReader, BitWriter, ChecksumFrame, CongestionReason,
    DEFAULT_MAX_RETRIES, FragmentAssembler, Opcode, ReliableUdpState, ReorderBuffer, decode_ack,
    decode_close, decode_commands, decode_frame, dequantize_angle, dequantize_len, encode_ack,
    encode_close, encode_commands, encode_frame, fragment_frames, fragment_payload, is_clock_nonce,
    is_newer_seq, quantize_angle, quantize_len,
};
use engine_webrtc_protocol::secure::{ClientHandshake, Credential, UdpSecret};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// Deterministic 64-byte payload used by the reliable/reorder/secure benches.
fn bench_payload() -> Vec<u8> {
    vec![42u8; 64]
}

/// Reliable state with `n` packets tracked as in-flight at `now_ms`
/// (`track_sent` bypasses the congestion window, so exactly `n` are held).
fn bench_reliable_state(n: u16, payload: &[u8]) -> ReliableUdpState {
    let mut state = ReliableUdpState::new();
    for seq in 1..=n {
        state.track_sent(seq, Bytes::copy_from_slice(payload), 1000);
    }
    state
}

// ---------------------------------------------------------------------------
// frames.rs + fragment.rs (existing benches kept, additions below)
// ---------------------------------------------------------------------------

fn bench_protocol(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");
    let mut scratch = BytesMut::with_capacity(128);
    let data = [42u8; 64];

    g.bench_function("encode_64b", |b| {
        b.iter(|| {
            black_box(encode_frame(
                Opcode::Input,
                0,
                1,
                100,
                black_box(&data),
                &mut scratch,
            ))
        });
    });

    let encoded = encode_frame(Opcode::Input, 0, 1, 100, &data, &mut scratch);
    g.bench_function("decode_64b", |b| {
        b.iter(|| black_box(decode_frame(black_box(&encoded)).unwrap()));
    });

    let big = vec![0xABu8; 4096];
    let frags = fragment_payload(7, &big).unwrap();
    g.bench_function("fragment_4kb", |b| {
        b.iter(|| black_box(fragment_payload(7, black_box(&big)).unwrap()));
    });

    g.bench_function("reassemble_4kb", |b| {
        b.iter(|| {
            let mut asm = FragmentAssembler::new();
            for f in &frags {
                let _ = asm.push(black_box(f), 100).unwrap();
            }
        });
    });

    let ack = AckFrame::new(1, 500, 0xABCD_0001);
    let ack_bytes = ack.as_bytes();
    g.bench_function("ack_frame_from_bytes", |b| {
        b.iter(|| black_box(AckFrame::from_bytes(black_box(ack_bytes)).unwrap()));
    });

    let csum = ChecksumFrame::new(1280, 0xDEAD_BEEF);
    let csum_bytes = csum.as_bytes();
    g.bench_function("checksum_frame_from_bytes", |b| {
        b.iter(|| black_box(ChecksumFrame::from_bytes(black_box(csum_bytes)).unwrap()));
    });

    g.bench_function("quantize_dequantize_len", |b| {
        b.iter(|| {
            let q = quantize_len(black_box(123.45));
            black_box(dequantize_len(q));
        });
    });

    g.bench_function("quantize_dequantize_angle", |b| {
        b.iter(|| {
            let q = quantize_angle(black_box(std::f32::consts::FRAC_PI_2));
            black_box(dequantize_angle(q));
        });
    });

    g.bench_function("is_newer_seq_wraparound", |b| {
        b.iter(|| black_box(is_newer_seq(black_box(2), black_box(u16::MAX - 1))));
    });

    // --- frames.rs additions ---
    let header = engine_webrtc_protocol::FrameHeader::new(
        Opcode::Delta,
        engine_webrtc_protocol::FrameFlags::RELIABLE.bits(),
        42,
        1234,
    );

    g.bench_function("frame_header_new", |b| {
        b.iter(|| {
            black_box(engine_webrtc_protocol::FrameHeader::new(
                black_box(Opcode::Delta),
                black_box(engine_webrtc_protocol::FrameFlags::RELIABLE.bits()),
                black_box(42u16),
                black_box(1234u32),
            ))
        });
    });

    g.bench_function("frame_header_opcode_getter", |b| {
        b.iter(|| black_box(header.opcode().is_ok()));
    });

    g.bench_function("frame_header_frame_flags_getter", |b| {
        b.iter(|| black_box(header.frame_flags()));
    });

    g.bench_function("opcode_try_from_valid", |b| {
        b.iter(|| black_box(Opcode::try_from(black_box(3u8)).is_ok()));
    });

    g.bench_function("opcode_try_from_invalid", |b| {
        b.iter(|| black_box(Opcode::try_from(black_box(200u8)).is_err()));
    });

    g.bench_function("frame_flags_empty", |b| {
        b.iter(|| black_box(engine_webrtc_protocol::FrameFlags::empty().bits()));
    });

    g.bench_function("frame_flags_all", |b| {
        b.iter(|| black_box(engine_webrtc_protocol::FrameFlags::all().bits()));
    });

    g.bench_function("ack_frame_new", |b| {
        b.iter(|| black_box(AckFrame::new(black_box(1u8), black_box(500u16), black_box(0xABCD_0001u32))));
    });

    g.bench_function("ack_frame_as_bytes", |b| {
        b.iter(|| black_box(ack.as_bytes().len()));
    });

    g.bench_function("checksum_frame_new", |b| {
        b.iter(|| black_box(ChecksumFrame::new(black_box(1280u32), black_box(0xDEAD_BEEFu64))));
    });

    g.bench_function("checksum_frame_as_bytes", |b| {
        b.iter(|| black_box(csum.as_bytes().len()));
    });

    // --- fragment.rs additions ---
    // `fragment_frames` wraps the payload fragments into ready-to-send frames
    // with per-fragment sequence numbers from the closure.
    let mut next_seq = 0u16;
    g.bench_function("fragment_frames_4kb", |b| {
        b.iter(|| {
            black_box(fragment_frames(black_box(7u16), true, black_box(&big), || {
                next_seq = next_seq.wrapping_add(1);
                next_seq
            }, &mut scratch)
            .unwrap())
        });
    });

    // Assembler with 4 partially-received messages (first fragment only).
    let partial_parts: Vec<Vec<Bytes>> = (1..=4u16)
        .map(|msg_id| fragment_payload(msg_id, &vec![0u8; 2600]).unwrap())
        .collect();

    g.bench_function("assembler_pending_count_4", |b| {
        let mut asm = FragmentAssembler::new();
        for (i, parts) in partial_parts.iter().enumerate() {
            let _ = asm.push(&parts[0], 100 + i as u64);
        }
        b.iter(|| black_box(asm.pending_count()));
    });

    g.bench_function("assembler_prune_expired_4", |b| {
        b.iter_batched(
            || {
                let mut asm = FragmentAssembler::new();
                for (i, parts) in partial_parts.iter().enumerate() {
                    let _ = asm.push(&parts[0], 100 + i as u64);
                }
                asm
            },
            |mut asm| asm.prune_expired(1000),
            BatchSize::SmallInput,
        );
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// bitstream.rs
// ---------------------------------------------------------------------------

fn bench_bitstream(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");

    // Reader fixture buffer: 128 bytes of alternating-bit pattern.
    let mut writer = BitWriter::with_capacity(256);
    writer.write_bytes(&[0xA5u8; 128]);
    let bit_buf = writer.finish();

    // Quantized fixture buffer: 16-bit float + 3×14-bit vec3 axes.
    let mut writer = BitWriter::with_capacity(64);
    writer.write_float_quantized(37.5, 0.0, 100.0, 16);
    writer.write_vec3_quantized([1.0, 2.0, 3.0], -100.0, 100.0, 14);
    let quant_buf = writer.finish();

    // Writer pre-filled with 1024 flushed bits (for the getter benches).
    let mut filled = BitWriter::with_capacity(256);
    filled.write_bytes(&[0xA5u8; 128]);

    // Reusable scratch writer for the mutating write benches (`clear` is an
    // O(1) bookkeeping reset, so it adds no per-iteration noise).
    let mut write_scratch = BitWriter::with_capacity(256);
    write_scratch.write_bytes(&[0xA5u8; 128]);

    g.bench_function("bit_writer_new", |b| {
        b.iter(|| black_box(BitWriter::new()));
    });

    g.bench_function("bit_writer_with_capacity_128", |b| {
        b.iter(|| black_box(BitWriter::with_capacity(black_box(128))));
    });

    g.bench_function("bit_writer_write_bit", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_bit(black_box(true));
        });
    });

    g.bench_function("bit_writer_write_bits_13", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_bits(black_box(0x1FFFu64), black_box(13));
        });
    });

    g.bench_function("bit_writer_write_signed_bits_13", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_signed_bits(black_box(-4095i64), black_box(13));
        });
    });

    g.bench_function("bit_writer_write_u8", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_u8(black_box(0xABu8));
        });
    });

    g.bench_function("bit_writer_write_u16_16bits", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_u16(black_box(0xBEEFu16), black_box(16));
        });
    });

    g.bench_function("bit_writer_write_u32_32bits", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_u32(black_box(0xDEAD_BEEFu32), black_box(32));
        });
    });

    g.bench_function("bit_writer_write_bytes_64", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_bytes(black_box(&[0x5Au8; 64]));
        });
    });

    g.bench_function("bit_writer_write_float_quantized_16bits", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_float_quantized(black_box(37.5f32), black_box(0.0f32), black_box(100.0f32), black_box(16));
        });
    });

    g.bench_function("bit_writer_write_vec3_quantized_14bits", |b| {
        b.iter(|| {
            write_scratch.clear();
            write_scratch.write_vec3_quantized(black_box([1.0f32, 2.0, 3.0]), black_box(-100.0f32), black_box(100.0f32), black_box(14));
        });
    });

    // Flush of a writer holding unaligned tail bits (13 written → 5 pending).
    g.bench_function("bit_writer_flush_partial", |b| {
        b.iter_batched(
            || {
                let mut w = BitWriter::with_capacity(8);
                w.write_bits(0x1FFF, 13);
                w
            },
            |mut w| black_box(w.flush().len()),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("bit_writer_finish_1024_bits", |b| {
        b.iter_batched(
            || {
                let mut w = BitWriter::with_capacity(256);
                w.write_bytes(&[0xA5u8; 128]);
                w
            },
            |w| black_box(w.finish().len()),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("bit_writer_clear_1024_bits", |b| {
        b.iter_batched(
            || {
                let mut w = BitWriter::with_capacity(256);
                w.write_bytes(&[0xA5u8; 128]);
                w
            },
            |mut w| w.clear(),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("bit_writer_total_bits_1024", |b| {
        b.iter(|| black_box(filled.total_bits()));
    });

    g.bench_function("bit_writer_flushed_bytes_128", |b| {
        b.iter(|| black_box(filled.flushed_bytes()));
    });

    g.bench_function("bit_writer_total_bytes_128", |b| {
        b.iter(|| black_box(filled.total_bytes()));
    });

    g.bench_function("bit_reader_new", |b| {
        b.iter(|| black_box(BitReader::new(black_box(&bit_buf))));
    });

    g.bench_function("bit_reader_read_bits_13", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_bits(black_box(13)));
        });
    });

    g.bench_function("bit_reader_read_bit", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_bit());
        });
    });

    g.bench_function("bit_reader_read_signed_bits_13", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_signed_bits(black_box(13)));
        });
    });

    g.bench_function("bit_reader_read_u8", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_u8());
        });
    });

    g.bench_function("bit_reader_read_u16_16bits", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_u16(black_box(16)));
        });
    });

    g.bench_function("bit_reader_read_u32_32bits", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_u32(black_box(32)));
        });
    });

    g.bench_function("bit_reader_read_bytes_64", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&bit_buf));
            black_box(r.read_bytes(black_box(64)));
        });
    });

    g.bench_function("bit_reader_read_float_quantized_16bits", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&quant_buf));
            black_box(r.read_float_quantized(black_box(0.0f32), black_box(100.0f32), black_box(16)));
        });
    });

    g.bench_function("bit_reader_read_vec3_quantized_14bits", |b| {
        b.iter(|| {
            let mut r = BitReader::new(black_box(&quant_buf));
            black_box(r.read_vec3_quantized(black_box(-100.0f32), black_box(100.0f32), black_box(14)));
        });
    });

    g.bench_function("bit_reader_total_bits_read_0", |b| {
        b.iter(|| {
            let r = BitReader::new(black_box(&bit_buf));
            black_box(r.total_bits_read());
        });
    });

    g.bench_function("bit_reader_bits_remaining_1024", |b| {
        b.iter(|| {
            let r = BitReader::new(black_box(&bit_buf));
            black_box(r.bits_remaining());
        });
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// command.rs
// ---------------------------------------------------------------------------

fn bench_command(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");

    // 10 commands × 20 bytes, encoded once for the decode bench.
    let commands: Vec<Vec<u8>> = (0..10u8)
        .map(|i| {
            let mut cmd = vec![0u8; 20];
            cmd[0] = i;
            cmd
        })
        .collect();
    let mut encoded = Vec::with_capacity(256);
    encode_commands(&mut encoded, 1000, commands.iter().map(|c| c.as_slice()));
    let mut out = Vec::with_capacity(256);

    g.bench_function("command_encode_10x20b", |b| {
        b.iter(|| {
            out.clear();
            encode_commands(
                &mut out,
                black_box(1000u32),
                black_box(commands.iter().map(|c| c.as_slice())),
            );
            black_box(out.len());
        });
    });

    g.bench_function("command_decode_10x20b", |b| {
        b.iter(|| black_box(decode_commands(black_box(&encoded)).is_some()));
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// congestion.rs
// ---------------------------------------------------------------------------

fn bench_congestion(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");

    let controller = AimdController::new(AimdConfig::default());

    g.bench_function("aimd_controller_new", |b| {
        b.iter(|| black_box(AimdController::new(black_box(AimdConfig::default()))));
    });

    g.bench_function("aimd_cwnd", |b| {
        b.iter(|| black_box(controller.cwnd()));
    });

    g.bench_function("aimd_cwnd_packets", |b| {
        b.iter(|| black_box(controller.cwnd_packets()));
    });

    g.bench_function("aimd_ssthresh", |b| {
        b.iter(|| black_box(controller.ssthresh()));
    });

    g.bench_function("aimd_state", |b| {
        b.iter(|| black_box(controller.state()));
    });

    g.bench_function("aimd_in_recovery", |b| {
        b.iter(|| black_box(controller.in_recovery()));
    });

    // State mutates per acknowledgement: fresh clone per iteration.
    g.bench_function("aimd_on_packet_acked", |b| {
        b.iter_batched(
            || controller.clone(),
            |mut ctl| {
                ctl.on_packet_acked(black_box(100u64), black_box(112u64), black_box(Some(12.0f64)), black_box(Some(50.0f64)))
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("aimd_on_congestion_event", |b| {
        b.iter_batched(
            || controller.clone(),
            |mut ctl| ctl.on_congestion_event(black_box(200u64), black_box(CongestionReason::PacketLoss)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("aimd_reset", |b| {
        b.iter_batched(
            || controller.clone(),
            |mut ctl| ctl.reset(),
            BatchSize::SmallInput,
        );
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// reliable.rs
// ---------------------------------------------------------------------------

fn bench_reliable(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");

    let payload = Bytes::from(bench_payload());
    let mut scratch = BytesMut::with_capacity(128);

    let ack = AckFrame::new(1, 32, u32::MAX);
    let ack_packet = encode_ack(&ack, &mut scratch);
    let close_packet = encode_close(1000, &mut scratch);

    // State with a full initial window (10) of in-flight packets.
    let in_flight = bench_reliable_state(32, &payload);

    // --- ack / close helpers ---
    g.bench_function("encode_ack_frame", |b| {
        b.iter(|| black_box(encode_ack(black_box(&ack), &mut scratch)));
    });

    g.bench_function("decode_ack_frame", |b| {
        b.iter(|| black_box(decode_ack(black_box(&ack_packet)).is_some()));
    });

    g.bench_function("encode_close_packet", |b| {
        b.iter(|| black_box(encode_close(black_box(1000u16), &mut scratch)));
    });

    g.bench_function("decode_close_packet", |b| {
        b.iter(|| black_box(decode_close(black_box(&close_packet)).is_some()));
    });

    g.bench_function("is_clock_nonce", |b| {
        b.iter(|| black_box(is_clock_nonce(black_box(0xC100_0001u32))));
    });

    // --- ReliableUdpState ---
    g.bench_function("reliable_state_new", |b| {
        b.iter(|| black_box(ReliableUdpState::new()));
    });

    g.bench_function("reliable_state_with_congestion", |b| {
        b.iter(|| black_box(ReliableUdpState::with_congestion(black_box(AimdConfig::default()))));
    });

    g.bench_function("reliable_rto_ms", |b| {
        b.iter(|| black_box(in_flight.rto_ms()));
    });

    g.bench_function("reliable_srtt_ms", |b| {
        b.iter(|| black_box(in_flight.srtt_ms()));
    });

    g.bench_function("reliable_rttvar_ms", |b| {
        b.iter(|| black_box(in_flight.rttvar_ms()));
    });

    g.bench_function("reliable_is_broken", |b| {
        b.iter(|| black_box(in_flight.is_broken()));
    });

    g.bench_function("reliable_next_tx_seq", |b| {
        let mut state = ReliableUdpState::new();
        b.iter(|| black_box(state.next_tx_seq()));
    });

    // Pipeline: submit a full window, acknowledge everything, drain backlog.
    g.bench_function("reliable_submit_32_ack_all_release", |b| {
        b.iter(|| {
            let mut state = ReliableUdpState::new();
            for seq in 1..=32u16 {
                black_box(state.submit(seq, payload.clone(), black_box(1000u64 + seq as u64)));
            }
            state.on_ack(black_box(32u16), black_box(u32::MAX));
            black_box(state.release(black_box(1100u64)));
        });
    });

    // Submit with a full window: the packet is queued to the backlog.
    g.bench_function("reliable_submit_to_backlog_full_window", |b| {
        b.iter_batched(
            || bench_reliable_state(10, &payload),
            |mut state| black_box(state.submit(black_box(11u16), payload.clone(), black_box(1100u64))),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_release_backlog_10", |b| {
        b.iter_batched(
            || {
                // Rebuild the primed state in setup: 20 submits (10 sent,
                // 10 backlog), then ack all sent packets so the backlog can
                // drain into the empty window.
                let mut state = bench_reliable_state(0, &payload);
                for seq in 1..=20u16 {
                    state.submit(seq, payload.clone(), 1000);
                }
                state.on_ack(10, u32::MAX);
                state
            },
            |mut state| black_box(state.release(black_box(1100u64)).len()),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_track_sent_1", |b| {
        b.iter_batched(
            || ReliableUdpState::new(),
            |mut state| state.track_sent(black_box(1u16), payload.clone(), black_box(1000u64)),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_on_ack_32", |b| {
        b.iter_batched(
            || bench_reliable_state(32, &payload),
            |mut state| state.on_ack(black_box(32u16), black_box(u32::MAX)),
            BatchSize::SmallInput,
        );
    });

    // Acknowledgement that times an RTT sample and feeds congestion control.
    g.bench_function("reliable_on_ack_at_32_rtt", |b| {
        b.iter_batched(
            || bench_reliable_state(32, &payload),
            |mut state| {
                black_box(state.on_ack_at(black_box(32u16), black_box(u32::MAX), black_box(1012u64)))
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_collect_retransmits_32", |b| {
        b.iter_batched(
            || bench_reliable_state(32, &payload),
            |mut state| {
                black_box(
                    state
                        .collect_retransmits(black_box(1100u64), black_box(50u64), black_box(DEFAULT_MAX_RETRIES))
                        .len(),
                )
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_retransmit_due_32", |b| {
        b.iter_batched(
            || bench_reliable_state(32, &payload),
            |mut state| black_box(state.retransmit_due(black_box(1100u64)).len()),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("reliable_congestion_ref", |b| {
        b.iter(|| black_box(in_flight.congestion().cwnd()));
    });

    g.bench_function("reliable_congestion_mut_ref", |b| {
        let mut state = bench_reliable_state(0, &payload);
        b.iter(|| black_box(state.congestion_mut().cwnd()));
    });

    g.bench_function("reliable_cwnd", |b| {
        b.iter(|| black_box(in_flight.cwnd()));
    });

    g.bench_function("reliable_cwnd_packets", |b| {
        b.iter(|| black_box(in_flight.cwnd_packets()));
    });

    g.bench_function("reliable_ssthresh", |b| {
        b.iter(|| black_box(in_flight.ssthresh()));
    });

    g.bench_function("reliable_congestion_state", |b| {
        b.iter(|| black_box(in_flight.congestion_state()));
    });

    g.bench_function("reliable_in_flight_count_32", |b| {
        b.iter(|| black_box(in_flight.in_flight_count()));
    });

    g.bench_function("reliable_backlog_count_0", |b| {
        b.iter(|| black_box(in_flight.backlog_count()));
    });

    g.bench_function("reliable_on_receive_new_seq", |b| {
        b.iter_batched(
            || ReliableUdpState::new(),
            |mut state| {
                let (is_new, ack_frame) = state.on_receive(black_box(5u16));
                black_box((is_new, ack_frame))
            },
            BatchSize::SmallInput,
        );
    });

    // --- ReorderBuffer::push ---
    // In-order delivery: every push hands its packet straight on.
    g.bench_function("reorder_push_in_order_32", |b| {
        b.iter(|| {
            let mut reorder = ReorderBuffer::default();
            for seq in 1..=32u16 {
                black_box(reorder.push(seq, payload.clone(), black_box(100u64)));
            }
        });
    });

    // Out-of-order: evens pre-held in setup, odds pushed per iteration release
    // each held even next to its odd.
    g.bench_function("reorder_push_out_of_order_16", |b| {
        b.iter_batched(
            || {
                let mut reorder = ReorderBuffer::default();
                for seq in (2..=30u16).step_by(2) {
                    reorder.push(seq, payload.clone(), 100);
                }
                reorder
            },
            |mut reorder| {
                for seq in (1..30u16).step_by(2) {
                    black_box(reorder.push(seq, payload.clone(), black_box(100u64)));
                }
            },
            BatchSize::LargeInput,
        );
    });

    // Gap timeout: the held even is hopeless (8 s gap), so pushing the odd
    // releases both.
    g.bench_function("reorder_push_gap_timeout", |b| {
        b.iter_batched(
            || {
                let mut reorder = ReorderBuffer::default();
                reorder.push(2, payload.clone(), 0);
                reorder
            },
            |mut reorder| black_box(reorder.push(black_box(3u16), payload.clone(), black_box(8000u64)).len()),
            BatchSize::SmallInput,
        );
    });

    g.finish();
}

// ---------------------------------------------------------------------------
// secure.rs (feature `secure`, in-process — no sockets)
// ---------------------------------------------------------------------------

fn bench_secure(c: &mut Criterion) {
    let mut g = c.benchmark_group("engine_webrtc_protocol");

    // Session fixture: one credential, both ends of one established link, and
    // the issuing server secret (kept for the `issue`/`accept` benches).
    let secret = UdpSecret::random().expect("OS randomness available");
    let credential_text = secret.issue("bench-seat-token-0001").expect("issue");
    let credential = Credential::parse(&credential_text).expect("parse credential");
    let handshake = ClientHandshake::new(&credential).expect("client handshake");
    let accepted = secret.accept(handshake.hello()).expect("server accept");
    let welcome = accepted.welcome;
    let mut client_link = handshake.finish(&welcome).expect("client link");
    let mut server_link = accepted.link;
    let frame = bench_payload();

    g.bench_function("udp_secret_random", |b| {
        b.iter_batched(
            || (),
            |_s| black_box(UdpSecret::random().is_some()),
            BatchSize::SmallInput,
        );
    });

    g.bench_function("udp_secret_issue_seat_token", |b| {
        b.iter(|| black_box(secret.issue(black_box("bench-seat-token-0002")).is_some()));
    });

    g.bench_function("credential_parse_hex", |b| {
        b.iter(|| black_box(Credential::parse(black_box(&credential_text)).is_some()));
    });

    g.bench_function("client_handshake_new", |b| {
        b.iter(|| black_box(ClientHandshake::new(black_box(&credential)).is_some()));
    });

    g.bench_function("client_handshake_hello", |b| {
        b.iter(|| black_box(handshake.hello().len()));
    });

    // `finish` takes `&self`, so the prebuilt handshake/welcome pair is reused.
    g.bench_function("client_handshake_finish_welcome", |b| {
        b.iter(|| black_box(handshake.finish(black_box(&welcome)).is_some()));
    });

    g.bench_function("udp_secret_accept_hello", |b| {
        b.iter_batched(
            || ClientHandshake::new(&credential).unwrap(),
            |hs| black_box(secret.accept(hs.hello()).is_some()),
            BatchSize::SmallInput,
        );
    });

    // Full client+server handshake per iteration.
    g.bench_function("secure_handshake_full", |b| {
        b.iter_batched(
            || (),
            |_s| {
                let hs = ClientHandshake::new(&credential).unwrap();
                let accepted = secret.accept(hs.hello()).unwrap();
                black_box(hs.finish(&accepted.welcome).is_some());
            },
            BatchSize::SmallInput,
        );
    });

    g.bench_function("secure_link_seal_64b", |b| {
        b.iter(|| black_box(client_link.seal(black_box(&frame)).is_some()));
    });

    // Replay protection: each `open` needs a freshly sealed packet, produced by
    // the client link in setup.
    g.bench_function("secure_link_open_64b", |b| {
        b.iter_batched(
            || client_link.seal(black_box(&frame)).unwrap(),
            |packet| black_box(server_link.open(black_box(&packet)).is_some()),
            BatchSize::SmallInput,
        );
    });

    g.finish();
}

criterion_group!(
    benches,
    bench_protocol,
    bench_bitstream,
    bench_command,
    bench_congestion,
    bench_reliable,
    bench_secure
);
criterion_main!(benches);
