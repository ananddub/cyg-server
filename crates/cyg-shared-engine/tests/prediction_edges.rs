//! Prediction / reconciliation edge cases, plus wire-codec properties.

use cyg_shared_engine::wasm_step::{WorldReader, WorldValue, read_vec, write_vec};
use cyg_shared_engine::{
    InputBuffer, ReconcileOutcome, decode_tagged_command, encode_tagged_command, reconcile,
};
use proptest::prelude::*;

fn add(s: &mut i64, i: &i64, _dt: f32) {
    *s += *i;
}

#[test]
fn wrapping_sequence_acks() {
    let mut b = InputBuffer::default();
    for seq in [u32::MAX - 1, u32::MAX, 0, 1, 2] {
        b.push(seq, 0.0, 1i64);
    }
    b.ack(0); // wraps: drops MAX-1, MAX, 0
    assert_eq!(b.len(), 2);
    assert_eq!(b.iter().map(|p| p.seq).collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(b.last_acked_seq(), 0);
}

#[test]
fn stale_ack_drops_nothing_and_zero_cap_clamps_to_one() {
    let mut b = InputBuffer::new(0);
    b.push(10, 0.0, 1i64);
    b.push(11, 0.0, 1i64); // evicts 10
    assert_eq!(b.len(), 1);
    b.ack(5);
    assert_eq!(b.len(), 1);
    b.ack(11);
    assert!(b.is_empty());
}

#[test]
fn overflow_evicts_oldest() {
    let mut b = InputBuffer::new(3);
    for s in 1..=5 {
        b.push(s, 0.0, 0i64);
    }
    assert_eq!(b.iter().map(|p| p.seq).collect::<Vec<_>>(), vec![3, 4, 5]);
}

#[test]
fn reconcile_with_empty_buffer_and_full_ack() {
    let mut cur = 5i64;
    let mut b = InputBuffer::default();
    let o = reconcile(&mut cur, 5, 0, &mut b, &add, |a, b| a == b);
    assert_eq!(o, ReconcileOutcome::Matched { replayed_steps: 0 });
    let o = reconcile(&mut cur, 9, 0, &mut b, &add, |a, b| a == b);
    assert_eq!(o, ReconcileOutcome::Corrected { replayed_steps: 0 });
    assert_eq!(cur, 9);

    b.push(1, 0.0, 1);
    let o = reconcile(&mut cur, 100, 1, &mut b, &add, |a, b| a == b);
    assert_eq!(o, ReconcileOutcome::Corrected { replayed_steps: 0 });
    assert_eq!(cur, 100);
}

#[test]
fn tagged_command_edges() {
    assert_eq!(decode_tagged_command(&[]), None);
    assert_eq!(decode_tagged_command(&[1]), None);
    assert_eq!(decode_tagged_command(&[1, 0]), Some((1, &[][..])));
    assert_eq!(encode_tagged_command(0x0102, &[9]), vec![2, 1, 9]);
}

#[test]
fn write_vec_clamps_and_read_vec_rejects_truncation() {
    let mut out = Vec::new();
    write_vec(&mut out, &[1u8, 2, 3, 4], 2);
    assert_eq!(out, [2, 0, 1, 2]);
    let mut r = WorldReader::new(&out);
    assert_eq!(read_vec::<u8>(&mut r, 2), Some(vec![1, 2]));
    // count claims 3 but only 1 byte follows
    let mut r = WorldReader::new(&[3, 0, 1]);
    assert_eq!(read_vec::<u8>(&mut r, 8), None);
    // huge count must not preallocate/overflow
    let mut r = WorldReader::new(&[0xff, 0xff]);
    assert_eq!(read_vec::<u32>(&mut r, 65535), None);
}

#[test]
fn bool_and_scalars_roundtrip() {
    let mut out = Vec::new();
    (-1.5f32).write(&mut out);
    7u16.write(&mut out);
    true.write(&mut out);
    let mut r = WorldReader::new(&out);
    assert_eq!(f32::read(&mut r), Some(-1.5));
    assert_eq!(u16::read(&mut r), Some(7));
    assert_eq!(bool::read(&mut r), Some(true));
    assert_eq!(r.remaining(), 0);
    assert_eq!(u8::read(&mut r), None);
    assert_eq!(bool::read(&mut WorldReader::new(&[2])), Some(true));
}

proptest! {
    /// Reconciling at any ack equals the straight fold over all inputs.
    #[test]
    fn reconcile_matches_server_fold(inputs in proptest::collection::vec(-100i64..100, 0..64), ack in 0usize..70) {
        let mut buf = InputBuffer::default();
        let mut client = 0i64;
        for (i, v) in inputs.iter().enumerate() {
            add(&mut client, v, 0.0);
            buf.push(i as u32 + 1, 0.0, *v);
        }
        let ack = ack.min(inputs.len());
        let server: i64 = inputs[..ack].iter().sum();
        let o = reconcile(&mut client, server, ack as u32, &mut buf, &add, |a, b| a == b);
        prop_assert_eq!(o, ReconcileOutcome::Matched { replayed_steps: inputs.len() - ack });
        prop_assert_eq!(client, inputs.iter().sum::<i64>());
    }

    /// A diverged server state is always corrected to server + pending replay.
    #[test]
    fn divergence_is_corrected(inputs in proptest::collection::vec(1i64..10, 1..32), skew in 1i64..1000) {
        let mut buf = InputBuffer::default();
        let mut client = 0i64;
        for (i, v) in inputs.iter().enumerate() {
            add(&mut client, v, 0.0);
            buf.push(i as u32 + 1, 0.0, *v);
        }
        let o = reconcile(&mut client, skew, 0, &mut buf, &add, |a, b| a == b);
        let corrected = matches!(o, ReconcileOutcome::Corrected { .. });
        prop_assert!(corrected);
        prop_assert_eq!(client, skew + inputs.iter().sum::<i64>());
    }

    #[test]
    fn tagged_roundtrip(op in any::<u16>(), payload in proptest::collection::vec(any::<u8>(), 0..64)) {
        let f = encode_tagged_command(op, &payload);
        prop_assert_eq!(decode_tagged_command(&f), Some((op, &payload[..])));
    }

    #[test]
    fn vec_roundtrip(items in proptest::collection::vec(any::<i32>(), 0..40), max in 1usize..40) {
        let mut out = Vec::new();
        write_vec(&mut out, &items, max);
        let mut r = WorldReader::new(&out);
        let got = read_vec::<i32>(&mut r, max).unwrap();
        prop_assert_eq!(&got[..], &items[..items.len().min(max)]);
        prop_assert_eq!(r.remaining(), 0);
    }
}

#[test]
fn fuzz_tagged_and_vec_never_panic() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Some((op, body)) = decode_tagged_command(bytes) {
            assert_eq!(encode_tagged_command(op, body), bytes);
        }
        let mut r = WorldReader::new(bytes);
        let _ = read_vec::<f64>(&mut r, 16);
    });
}
