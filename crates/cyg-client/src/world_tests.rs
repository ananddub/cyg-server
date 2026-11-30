//! Client-only command contexts ("worlds"): kept per command, never sent, replayed
//! with the same bytes on every rollback.

use proptest::prelude::*;
use smol_str::SmolStr;

use crate::core::{ClientState, OP_UPSERT, TAG_COMMAND_ACK, TAG_SCHEMA, TAG_STATE};
use crate::interpolation::FieldRule;

const ENTITY: i32 = 3;

/// `x += command[0] * ctx[0]`: the command's distance, scaled by the frozen world.
fn step(values: &mut [f32], command: &[u8], ctx: &[u8]) {
    let scale = ctx.first().copied().map_or(1.0, f32::from);
    values[0] += f32::from(command[0]) * scale;
}

fn client() -> ClientState {
    let mut client = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    client.feed_packet(&schema);
    client
}

fn state(client: &mut ClientState, x: f32) {
    let mut packet = vec![TAG_STATE, OP_UPSERT, ENTITY as u8, 0, 0, 0, 0, 2];
    packet.extend_from_slice(&x.to_le_bytes());
    client.feed_packet(&packet);
}

fn ack(client: &mut ClientState, number: u32) {
    let mut payload = vec![TAG_COMMAND_ACK];
    payload.extend_from_slice(&number.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    client.feed_packet(&payload);
}

fn predicting(client: &mut ClientState) {
    client.predict(ENTITY, vec![(SmolStr::new("x"), FieldRule::default())]);
}

fn ctxs(client: &ClientState) -> Vec<(u32, Vec<u8>)> {
    client
        .pending_commands_ctx()
        .map(|(n, _, c)| (n, c.to_vec()))
        .collect()
}

#[test]
fn ctx_is_kept_per_command_and_never_sent() {
    let mut a = ClientState::new();
    let mut b = ClientState::new();
    let with = a.command_with_ctx(b"cmd", &[9, 9, 9]).unwrap();
    let without = b.command(b"cmd").unwrap();
    // Frames differ only in the packet sequence they carry, never in the payload.
    assert_eq!(with.len(), without.len());
    assert!(!with.windows(3).any(|w| w == [9, 9, 9]));
    assert_eq!(ctxs(&a), vec![(1, vec![9, 9, 9])]);
    assert_eq!(ctxs(&b), vec![(1, vec![])]);
}

#[test]
fn old_api_is_unchanged_and_sees_empty_ctx() {
    let mut c = ClientState::new();
    c.command(b"a");
    c.command_with_ctx(b"b", &[1]);
    let plain: Vec<_> = c.pending_commands().map(|(n, d)| (n, d.to_vec())).collect();
    assert_eq!(plain, vec![(1, b"a".to_vec()), (2, b"b".to_vec())]);
    assert_eq!(ctxs(&c), vec![(1, vec![]), (2, vec![1])]);
}

#[test]
fn oversize_ctx_is_refused_without_recording_anything() {
    let mut c = ClientState::new();
    assert!(c.command_with_ctx(b"x", &vec![0; crate::MAX_WORLD_BYTES + 1]).is_none());
    assert_eq!(c.last_command(), 0);
    assert_eq!(c.pending_commands().len(), 0);
    assert!(c.command_with_ctx(b"x", &vec![0; crate::MAX_WORLD_BYTES]).is_some());
}

#[test]
fn ack_prunes_contexts_in_lockstep() {
    let mut c = ClientState::new();
    for i in 0..5u8 {
        c.command_with_ctx(&[i], &[i]);
    }
    ack(&mut c, 3);
    assert_eq!(ctxs(&c), vec![(4, vec![3]), (5, vec![4])]);
    assert_eq!(c.pending_commands().len(), c.pending_commands_ctx().len());
}

#[test]
fn cap_drops_the_oldest_command_and_its_ctx_together() {
    let mut c = ClientState::new();
    for i in 0..200u32 {
        c.command_with_ctx(&[1], &i.to_le_bytes());
    }
    let all = ctxs(&c);
    assert_eq!(all.len(), c.pending_commands().len());
    assert!(all.len() <= 128);
    for (n, ctx) in all {
        assert_eq!(ctx, (n - 1).to_le_bytes(), "ctx stays with its own command {n}");
    }
}

#[test]
fn reconnect_clears_contexts() {
    let mut c = ClientState::new();
    c.command_with_ctx(b"a", &[1]);
    c.begin_resync();
    assert_eq!(c.pending_commands_ctx().len(), 0);
    c.command_with_ctx(b"b", &[2]);
    assert_eq!(ctxs(&c), vec![(2, vec![2])]);
}

#[test]
fn replay_uses_each_commands_own_frozen_ctx_and_old_replay_still_works() {
    let mut c = client();
    state(&mut c, 10.0);
    predicting(&mut c);
    // Three commands issued in worlds with different scales.
    for (distance, scale) in [(1u8, 1u8), (1, 10), (1, 100)] {
        c.predicted_command_ctx(&[distance], &[scale], step).unwrap();
    }
    assert_eq!(c.predicted(), Some(&[121.0][..]));

    // The server answers the first command (x = 11), then a later state arrives
    // and everything pending is replayed with the *original* worlds.
    state(&mut c, 11.0);
    ack(&mut c, 1);
    c.replay_prediction_ctx(step);
    assert_eq!(c.predicted(), Some(&[121.0][..]), "10 + 100 on top of 11");
    state(&mut c, 12.0);
    ack(&mut c, 1);
    c.replay_prediction_ctx(step);
    assert_eq!(c.predicted(), Some(&[122.0][..]));

    // The 2-argument replay sees empty ctx, i.e. scale 1.
    state(&mut c, 20.0);
    ack(&mut c, 1);
    c.replay_prediction(|v, cmd| v[0] += f32::from(cmd[0]));
    assert_eq!(c.predicted(), Some(&[22.0][..]));
}

proptest! {
    #[test]
    fn rollback_equals_a_straight_fold(
        cmds in proptest::collection::vec((1u8..5, 1u8..20), 1..40),
        ack_at in 0usize..40,
    ) {
        let mut c = client();
        state(&mut c, 0.0);
        predicting(&mut c);
        let mut server = 0.0f32;
        let mut full = 0.0f32;
        let ack_at = ack_at.min(cmds.len());
        for (i, (d, scale)) in cmds.iter().enumerate() {
            c.predicted_command_ctx(&[*d], &[*scale], step).unwrap();
            full += f32::from(*d) * f32::from(*scale);
            if i < ack_at { server = full; }
        }
        if ack_at > 0 {
            state(&mut c, server);
            ack(&mut c, ack_at as u32);
        }
        c.replay_prediction_ctx(step);
        prop_assert_eq!(c.predicted().map(|p| p[0]), Some(full));
    }
}
