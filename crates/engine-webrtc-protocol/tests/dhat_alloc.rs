//! DHAT heap-allocation verification for `engine-webrtc-protocol` hot paths.

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use bytes::BytesMut;
use engine_webrtc_protocol::{
    AimdConfig, AimdController, BitReader, BitWriter, CongestionReason, Opcode, decode_frame,
    encode_frame,
};

#[test]
fn dhat_zero_alloc_bitstream_and_frame_codec() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let mut writer = BitWriter::with_capacity(512);
    let mut frame_scratch = BytesMut::with_capacity(8192);
    let payload = [42u8; 64];

    // Warmup frame encoding
    let pkt = encode_frame(Opcode::Delta, 0, 1, 0, &payload, &mut frame_scratch);
    let _ = decode_frame(&pkt);

    let mut aimd = AimdController::new(AimdConfig::default());

    // ─── Measure hot-path allocations ────────────────────────────────────────
    let before = dhat::HeapStats::get();

    for i in 0..50u32 {
        writer.clear();
        writer.write_u32(i, 16);
        writer.write_vec3_quantized([1.5, 2.5, -3.5], -100.0, 100.0, 14);
        let bytes = writer.flush();

        let mut reader = BitReader::new(bytes);
        let _seq = reader.read_u32(16);
        let _vec = reader.read_vec3_quantized(-100.0, 100.0, 14);

        let frame = encode_frame(Opcode::Delta, 0, i as u16, 0, &payload, &mut frame_scratch);
        let _decoded = decode_frame(&frame).unwrap();

        aimd.on_packet_acked(i as u64 * 16, i as u64 * 16 + 20, Some(20.0), Some(20.0));
        if i == 25 {
            aimd.on_congestion_event(i as u64 * 16 + 20, CongestionReason::PacketLoss);
        }
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in bitstream/frame hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
}
