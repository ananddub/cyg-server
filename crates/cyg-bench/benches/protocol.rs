use bytes::BytesMut;
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use engine_webrtc_protocol::{
    AckFrame, ChecksumFrame, FragmentAssembler, Opcode, decode_frame, dequantize_angle,
    dequantize_len, encode_frame, fragment_payload, is_newer_seq, quantize_angle, quantize_len,
};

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

    g.finish();
}

criterion_group!(benches, bench_protocol);
criterion_main!(benches);
