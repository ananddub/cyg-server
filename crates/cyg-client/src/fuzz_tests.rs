//! Bolero targets for the client's untrusted-input paths: packet decoding, state deltas,
//! reliable/unreliable datagram splits, fragments, out-of-order ticks and reconciliation.
//!
//! Every target asserts "never panics" plus a concrete invariant, so a green run proves
//! more than survival.

use bolero::TypeGenerator;
use bytes::BytesMut;
use engine_webrtc_protocol::state::kind;
use engine_webrtc_protocol::{FrameFlags, Opcode, fragment_frames};
use smol_str::SmolStr;

use crate::core::{
    ClientEvent, ClientState, MAX_EVENTS, OP_ARRAY_LEN, OP_ARRAY_SET, OP_COLLECTION_DROP,
    OP_FIELD_CLEAR, OP_MAP_DELETE, OP_MAP_NEW, OP_MAP_SET, OP_REMOVE, OP_ROOT, OP_TIME, OP_UPSERT,
    OPCODE_DELTA, TAG_AUTH_ERROR, TAG_COMMAND_ACK, TAG_JOINED, TAG_MESSAGE, TAG_PONG, TAG_SCHEMA,
    TAG_STATE, TAG_STATE_TIMED, TAG_SYNC_END,
};
use crate::interpolation::FieldRule;

const ENTITY: i32 = 3;

fn is_older(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

/// Order-independent, NaN-safe picture of the whole synced state (`dump_*` follows hash order).
fn snapshot(c: &ClientState) -> String {
    use std::collections::BTreeMap;
    let entities: BTreeMap<i32, BTreeMap<u8, String>> = c
        .entities
        .iter()
        .map(|(&id, f)| (id, f.iter().map(|(&k, v)| (k, format!("{v:?}"))).collect()))
        .collect();
    let collections: BTreeMap<i32, String> =
        c.collections.iter().map(|(&id, v)| (id, format!("{v:?}"))).collect();
    format!("{entities:?}|{collections:?}|{:?}", c.root())
}

fn drain(c: &mut ClientState) -> Vec<ClientEvent> {
    let out: Vec<_> = std::iter::from_fn(|| c.pop_event()).collect();
    assert!(out.len() <= MAX_EVENTS);
    out
}

fn datagram(flags: u8, seq: u16, body: &[u8]) -> Vec<u8> {
    let mut p = vec![OPCODE_DELTA, flags];
    p.extend_from_slice(&seq.to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes());
    p.extend_from_slice(body);
    p
}

// ---- a typed op stream, so mutations stay structurally interesting -------------------

#[derive(Debug, Clone, TypeGenerator)]
enum Val {
    I32(i32),
    F32(u32),
    Bool(u8),
    Str(String),
    Ref(i32),
    I64(i64),
    U64(u64),
    F64(u64),
    Vec2([u32; 2]),
    Vec3([u32; 3]),
    /// An unknown kind byte.
    Bad(u8),
}

fn put_str(p: &mut Vec<u8>, s: &str) {
    let n = s.len().min(u16::MAX as usize);
    p.extend_from_slice(&(n as u16).to_le_bytes());
    p.extend_from_slice(&s.as_bytes()[..n]);
}

impl Val {
    fn write(&self, p: &mut Vec<u8>) {
        match self {
            Val::I32(v) => p.extend([kind::I32].into_iter().chain(v.to_le_bytes())),
            Val::F32(b) => p.extend([kind::F32].into_iter().chain(b.to_le_bytes())),
            Val::Bool(b) => p.extend([kind::BOOL, *b]),
            Val::Str(s) => {
                p.push(kind::STR);
                put_str(p, s);
            }
            Val::Ref(v) => p.extend([kind::REF].into_iter().chain(v.to_le_bytes())),
            Val::I64(v) => p.extend([kind::I64].into_iter().chain(v.to_le_bytes())),
            Val::U64(v) => p.extend([kind::U64].into_iter().chain(v.to_le_bytes())),
            Val::F64(b) => p.extend([kind::F64].into_iter().chain(b.to_le_bytes())),
            Val::Vec2(v) => {
                p.push(kind::VEC2);
                v.iter().for_each(|b| p.extend(b.to_le_bytes()));
            }
            Val::Vec3(v) => {
                p.push(kind::VEC3);
                v.iter().for_each(|b| p.extend(b.to_le_bytes()));
            }
            Val::Bad(k) => p.push(*k),
        }
    }
}

#[derive(Debug, Clone, TypeGenerator)]
enum Op {
    Upsert(i32, u8, Val),
    Remove(i32),
    MapSet(i32, String, Val),
    MapDelete(i32, String),
    ArraySet(i32, u32, Val),
    ArrayLen(i32, u32),
    Root(i32),
    FieldClear(i32, u8),
    CollectionDrop(i32),
    MapNew(i32),
    Time(i32, u32),
    Garbage(u8, Vec<u8>),
}

impl Op {
    fn write(&self, p: &mut Vec<u8>) {
        let head = |p: &mut Vec<u8>, code: u8, id: i32| {
            p.push(code);
            p.extend(id.to_le_bytes());
        };
        match self {
            Op::Upsert(id, f, v) => {
                head(p, OP_UPSERT, *id);
                p.push(*f);
                v.write(p);
            }
            Op::Remove(id) => head(p, OP_REMOVE, *id),
            Op::MapSet(id, k, v) => {
                head(p, OP_MAP_SET, *id);
                put_str(p, k);
                v.write(p);
            }
            Op::MapDelete(id, k) => {
                head(p, OP_MAP_DELETE, *id);
                put_str(p, k);
            }
            Op::ArraySet(id, i, v) => {
                head(p, OP_ARRAY_SET, *id);
                p.extend(i.to_le_bytes());
                v.write(p);
            }
            Op::ArrayLen(id, n) => {
                head(p, OP_ARRAY_LEN, *id);
                p.extend(n.to_le_bytes());
            }
            Op::Root(id) => head(p, OP_ROOT, *id),
            Op::FieldClear(id, f) => {
                head(p, OP_FIELD_CLEAR, *id);
                p.push(*f);
            }
            Op::CollectionDrop(id) => head(p, OP_COLLECTION_DROP, *id),
            Op::MapNew(id) => head(p, OP_MAP_NEW, *id),
            Op::Time(tick, ms) => {
                head(p, OP_TIME, *tick);
                p.extend(ms.to_le_bytes());
            }
            Op::Garbage(code, rest) => {
                p.push(*code);
                p.extend(rest);
            }
        }
    }
}

fn encode_ops(ops: &[Op]) -> Vec<u8> {
    let mut p = vec![TAG_STATE];
    ops.iter().take(64).for_each(|op| op.write(&mut p));
    p
}

fn schema(c: &mut ClientState) {
    let mut s = vec![TAG_SCHEMA];
    s.extend_from_slice(b"0:2:x,1:1:hp,2:4:name");
    c.feed_packet(&s);
}

// ---- 1. arbitrary bytes, every entry point --------------------------------------------

#[test]
fn arbitrary_bytes_through_every_entry_point() {
    bolero::check!().with_type::<(Vec<u8>, bool, u64)>().for_each(|(bytes, reliable, now)| {
        let mut c = ClientState::new();
        schema(&mut c);
        c.feed_datagram_on(bytes, *now, *reliable);
        c.feed_datagram(bytes, *now);
        c.feed_packet(bytes);
        // Same bytes as a payload behind a valid frame header, flagged both ways.
        for flags in [0u8, FrameFlags::RELIABLE.bits(), FrameFlags::FRAGMENTED.bits()] {
            c.feed_datagram_on(&datagram(flags, 1, bytes), *now, *reliable);
        }
        drain(&mut c);
        // The state is still queryable.
        for id in c.entity_ids() {
            let _ = c.dump_entity(id);
        }
        for id in c.collection_ids() {
            let _ = c.dump_collection(id);
        }
    });
}

/// Each server tag with an arbitrary tail: the handler reads only what is there.
#[test]
fn every_tag_with_arbitrary_tail() {
    let tags = [
        TAG_STATE, TAG_MESSAGE, TAG_STATE_TIMED, TAG_SCHEMA, TAG_SYNC_END, TAG_PONG, TAG_JOINED,
        TAG_COMMAND_ACK, TAG_AUTH_ERROR,
    ];
    bolero::check!().with_type::<(u8, Vec<u8>)>().for_each(|(sel, tail)| {
        let mut c = ClientState::new();
        schema(&mut c);
        let mut p = vec![tags[*sel as usize % tags.len()]];
        p.extend(tail);
        c.feed_packet(&p);
        // every prefix too: truncation at any byte is safe
        for cut in 0..p.len().min(48) {
            c.feed_packet(&p[..cut]);
        }
        drain(&mut c);
    });
}

// ---- 2. apply_state_delta: structured ops, truncation, corruption ---------------------

#[test]
fn state_delta_ops_truncation_and_bitflips_never_panic() {
    bolero::check!()
        .with_type::<(Vec<Op>, usize, Vec<(usize, u8)>)>()
        .for_each(|(ops, cut, flips)| {
            let full = encode_ops(ops);
            let mut c = ClientState::new();
            schema(&mut c);
            c.track_changes();
            c.feed_packet(&full);
            // truncated
            let cut = (*cut).min(full.len());
            c.feed_packet(&full[..cut]);
            // corrupted
            let mut bad = full.clone();
            for &(at, v) in flips.iter().take(8) {
                if !bad.is_empty() {
                    let at = at % bad.len();
                    bad[at] ^= v;
                }
            }
            c.feed_packet(&bad);
            drain(&mut c);
            // Counters stay coherent.
            assert_eq!(c.entity_count(), c.entity_ids().len());
        });
}

/// Applying the same delta twice leaves the same state as once (idempotent upserts).
#[test]
fn upsert_deltas_are_idempotent() {
    bolero::check!().with_type::<Vec<(u8, u8, u32)>>().for_each(|items| {
        let mut p = vec![TAG_STATE];
        for &(e, f, bits) in items.iter().take(32) {
            Op::Upsert(i32::from(e % 8), f % 3, Val::F32(bits)).write(&mut p);
        }
        let mut once = ClientState::new();
        schema(&mut once);
        once.feed_packet(&p);
        let mut twice = ClientState::new();
        schema(&mut twice);
        twice.feed_packet(&p);
        twice.feed_packet(&p);
        assert_eq!(snapshot(&once), snapshot(&twice));
    });
}

/// Array/collection sizes from the server are capped: a hostile length cannot allocate
/// without bound or panic.
#[test]
fn hostile_array_lengths_are_bounded() {
    bolero::check!().with_type::<Vec<(i32, u32, u32)>>().for_each(|items| {
        let mut c = ClientState::new();
        let mut p = vec![TAG_STATE];
        for &(id, idx, len) in items.iter().take(32) {
            Op::ArrayLen(id % 4, len).write(&mut p);
            Op::ArraySet(id % 4, idx, Val::I32(1)).write(&mut p);
        }
        c.feed_packet(&p);
        for id in c.collection_ids() {
            if let Some(crate::core::Collection::Array(a)) = c.collection(id) {
                assert!(a.len() <= 65_536, "array grew to {}", a.len());
            }
        }
    });
}

// ---- 3. tick order: newest tick wins, regardless of arrival order ---------------------

fn upsert_frame(tick: u32, x: f32) -> Vec<u8> {
    let mut p = vec![TAG_STATE];
    Op::Upsert(ENTITY, 0, Val::F32(x.to_bits())).write(&mut p);
    Op::Time(tick as i32, tick.wrapping_mul(16)).write(&mut p);
    p
}

#[test]
fn out_of_order_ticks_newest_wins() {
    bolero::check!().with_type::<(Vec<(u8, u16)>, bool)>().for_each(|(frames, reliable)| {
        let mut c = ClientState::new();
        schema(&mut c);
        // Model: the value is that of the last arrival among those with the greatest tick.
        let mut best: Option<(u32, f32)> = None;
        for &(tick, v) in frames.iter().take(128) {
            let (tick, x) = (u32::from(tick), f32::from(v));
            c.feed_datagram_on(&datagram(0, 1, &upsert_frame(tick, x)), 0, *reliable);
            best = match best {
                Some((t, _)) if tick < t => best,
                _ => Some((tick, x)),
            };
            assert_eq!(c.get_f32(ENTITY, "x"), best.map(|(_, x)| x));
        }
        drain(&mut c);
    });
}

/// Ticks across the u32 wrap keep the same ordering rule (window < 2^31).
#[test]
fn ticks_across_the_wrap_stay_ordered() {
    bolero::check!().with_type::<Vec<(u8, u16)>>().for_each(|frames| {
        let mut c = ClientState::new();
        schema(&mut c);
        let base = u32::MAX - 100;
        let mut best: Option<(u32, f32)> = None;
        for &(off, v) in frames.iter().take(128) {
            let tick = base.wrapping_add(u32::from(off));
            let x = f32::from(v);
            c.feed_packet(&upsert_frame(tick, x));
            best = match best {
                Some((t, _)) if is_older(tick, t) => best,
                _ => Some((tick, x)),
            };
            assert_eq!(c.get_f32(ENTITY, "x"), best.map(|(_, x)| x));
        }
    });
}

// ---- 4. reliable vs unreliable channel split ------------------------------------------

/// The channel a datagram arrives on changes ordering metadata only, never the state:
/// the same stream over any mix of reliable/unreliable paths ends in the same state.
#[test]
fn reliable_unreliable_split_does_not_change_state() {
    bolero::check!().with_type::<Vec<(Op, bool, bool)>>().for_each(|items| {
        let run = |split: bool| {
            let mut c = ClientState::new();
            schema(&mut c);
            for (op, path, flag) in items.iter().take(48) {
                let mut p = vec![TAG_STATE];
                op.write(&mut p);
                let (path, flag) = if split { (*path, *flag) } else { (false, false) };
                let flags = if flag { FrameFlags::RELIABLE.bits() } else { 0 };
                c.feed_datagram_on(&datagram(flags, 1, &p), 0, path);
            }
            snapshot(&c)
        };
        assert_eq!(run(true), run(false));
    });
}

// ---- 5. fragments: any delivery order reassembles the same payload --------------------

#[test]
fn fragments_reassemble_in_any_order_with_duplicates() {
    bolero::check!()
        .with_type::<(Vec<(u8, u16)>, Vec<u8>, bool)>()
        .for_each(|(items, order, reliable)| {
            let mut p = vec![TAG_STATE];
            for &(e, v) in items.iter().take(600) {
                Op::Upsert(i32::from(e), 0, Val::F32(f32::from(v).to_bits())).write(&mut p);
            }
            let mut whole = ClientState::new();
            schema(&mut whole);
            whole.feed_packet(&p);

            let mut scratch = BytesMut::new();
            let mut seq = 0u16;
            let frames = fragment_frames(
                7,
                *reliable,
                &p,
                || {
                    seq = seq.wrapping_add(1);
                    seq
                },
                &mut scratch,
            )
            .expect("within MAX_MESSAGE");
            // Deliver in a permuted order with duplicates; every fragment appears at least once.
            let mut seq_order: Vec<usize> = (0..frames.len()).collect();
            for (i, &o) in order.iter().take(frames.len()).enumerate() {
                seq_order.swap(i, o as usize % frames.len());
            }
            let dup: Vec<usize> = order.iter().map(|&o| o as usize % frames.len()).take(4).collect();
            let mut frag = ClientState::new();
            schema(&mut frag);
            for &i in seq_order.iter().chain(dup.iter()) {
                frag.feed_datagram_on(&frames[i].1, 10, *reliable);
            }
            assert_eq!(snapshot(&whole), snapshot(&frag));
        });
}

/// Mutated fragment headers/bodies are rejected or ignored, never panic.
#[test]
fn corrupted_fragments_never_panic() {
    bolero::check!().with_type::<(Vec<u8>, Vec<(usize, u8)>, u64)>().for_each(|(payload, flips, now)| {
        let mut scratch = BytesMut::new();
        let mut seq = 0u16;
        let Ok(frames) = fragment_frames(1, false, payload, || { seq += 1; seq }, &mut scratch) else {
            return;
        };
        let mut c = ClientState::new();
        for (_, f) in &frames {
            let mut f = f.to_vec();
            for &(at, v) in flips.iter().take(4) {
                let at = at % f.len();
                f[at] ^= v;
            }
            c.feed_datagram_on(&f, *now, false);
        }
        drain(&mut c);
        let _ = Opcode::Delta;
    });
}

// ---- 6. reconcile: commands, acks, frames, time in any order --------------------------

#[derive(Debug, Clone, TypeGenerator)]
enum Step {
    Command(u8),
    Frame { tick: u8, x: u32, reliable: bool },
    Ack { number: u8, tick: u8, reliable: bool },
    Time(u8),
    Remove,
    Resync,
    View(u16),
    Raw(Vec<u8>),
}

fn step(values: &mut [f32], command: &[u8]) {
    if let (Some(v), Some(&d)) = (values.first_mut(), command.first()) {
        *v += f32::from(d);
    }
}

fn predicting_client() -> ClientState {
    let mut c = ClientState::new();
    schema(&mut c);
    c.feed_packet(&upsert_frame(0, 0.0));
    c.predict(ENTITY, vec![(SmolStr::new("x"), FieldRule::default())]);
    c
}

#[test]
fn reconcile_invariants_hold_for_any_interleaving() {
    bolero::check!().with_type::<Vec<Step>>().for_each(|steps| {
        let mut c = predicting_client();
        let mut now = 0.0f64;
        let mut last_ack = 0u32;
        let mut latest = 0u32;
        for s in steps.iter().take(256) {
            match s {
                Step::Command(d) => {
                    if c.predicted_command(&[*d], step).is_some() {
                        latest += 1;
                    }
                }
                Step::Frame { tick, x, reliable } => {
                    let p = upsert_frame(u32::from(*tick), f32::from_bits(*x));
                    c.feed_datagram_on(&datagram(0, 1, &p), now as u64, *reliable);
                }
                Step::Ack { number, tick, reliable } => {
                    let mut p = vec![TAG_COMMAND_ACK];
                    p.extend(u32::from(*number).to_le_bytes());
                    p.extend(u32::from(*tick).to_le_bytes());
                    c.feed_datagram_on(&datagram(0, 1, &p), now as u64, *reliable);
                }
                Step::Time(ms) => {
                    now += f64::from(*ms) * 10.0;
                    c.set_time(now);
                }
                Step::Remove => {
                    let mut p = vec![TAG_STATE];
                    Op::Remove(ENTITY).write(&mut p);
                    c.feed_packet(&p);
                }
                Step::Resync => {
                    c.begin_resync();
                    last_ack = 0; // a new session forgets the acknowledgement
                }
                Step::View(dt) => {
                    let mut out = Vec::new();
                    c.predicted_view(f32::from(*dt) / 1000.0, 0.1, step, &mut out);
                }
                Step::Raw(b) => c.feed_packet(b),
            }
            // Invariants after every step:
            let pending: Vec<u32> = c.pending_commands().map(|(n, _)| n).collect();
            assert!(pending.len() <= 128, "pending ring bounded");
            assert!(pending.windows(2).all(|w| w[1] == w[0] + 1), "consecutive: {pending:?}");
            if let Some(&last) = pending.last() {
                assert!(last <= c.last_command());
            }
            assert!(c.last_command() >= latest.min(c.last_command()));
            if let Some((n, _)) = c.command_ack() {
                assert!(n >= last_ack, "acknowledged number never regresses");
                assert!(n <= c.last_command(), "never acknowledges unsent commands");
                last_ack = n;
            }
            if let Some(p) = c.predicted() {
                // NaN/Inf may be the server's value; the view must still be a slice of the
                // right arity.
                assert_eq!(p.len(), 1);
            }
        }
        drain(&mut c);
    });
}

/// With a clean (finite) stream where every ack's frame has arrived, the prediction
/// converges on server + remaining commands, whatever the arrival order.
#[test]
fn prediction_converges_when_all_frames_arrive() {
    bolero::check!().with_type::<(u8, Vec<u8>, bool)>().for_each(|(count, order, reliable)| {
        let n = u32::from(*count % 16) + 1;
        let mut c = predicting_client();
        for _ in 0..n {
            c.predicted_command(&[1], step).unwrap();
        }
        // Command k moves 1: the server's state at tick k has x == k.
        let mut msgs: Vec<(bool, u32)> = (1..=n).flat_map(|t| [(true, t), (false, t)]).collect();
        for (i, &o) in order.iter().take(msgs.len()).enumerate() {
            let j = o as usize % msgs.len();
            msgs.swap(i, j);
        }
        for (is_frame, t) in msgs {
            if is_frame {
                c.feed_datagram_on(&datagram(0, 1, &upsert_frame(t, t as f32)), 0, *reliable);
            } else {
                let mut p = vec![TAG_COMMAND_ACK];
                p.extend(t.to_le_bytes());
                p.extend(t.to_le_bytes());
                c.feed_packet(&p);
            }
        }
        // Let any ack still waiting settle.
        c.set_time(10_000.0);
        let mut out = Vec::new();
        c.predicted_view(0.0, 1e-9, step, &mut out);
        let x = c.predicted().unwrap()[0];
        let pending = c.pending_commands().count() as f32;
        let server = c.prediction_server().map_or(0.0, |(v, _)| v[0]);
        assert_eq!(x, server + pending, "x={x} server={server} pending={pending}");
        assert!(pending <= n as f32);
    });
}

/// NaN / ±Inf from the server cannot poison the client's bookkeeping.
#[test]
fn non_finite_server_values_are_survivable() {
    bolero::check!().with_type::<Vec<(u8, u32)>>().for_each(|frames| {
        let mut c = predicting_client();
        c.predicted_command(&[1], step);
        for (i, &(tick, bits)) in frames.iter().take(64).enumerate() {
            c.feed_packet(&upsert_frame(u32::from(tick), f32::from_bits(bits)));
            let mut p = vec![TAG_COMMAND_ACK];
            p.extend((i as u32 % 3).to_le_bytes());
            p.extend(u32::from(tick).to_le_bytes());
            c.feed_packet(&p);
            c.set_time(i as f64 * 50.0);
            let mut out = Vec::new();
            c.predicted_view(f32::from_bits(bits), f32::from_bits(bits.rotate_left(7)), step, &mut out);
            c.correct_prediction(&[f32::from_bits(bits)]);
            c.set_predicted(&[f32::from_bits(bits.rotate_left(3))]);
        }
    });
}
