use smol_str::SmolStr;

use crate::core::{ClientState, OP_UPSERT, TAG_COMMAND_ACK, TAG_SCHEMA, TAG_STATE};
use crate::interpolation::{Blend, FieldRule};
use crate::predictor::Predictor;

const ENTITY: i32 = 3;

/// The movement both sides run: the command's byte is the distance.
fn step(values: &mut [f32], command: &[u8]) {
    values[0] += f32::from(command[0]);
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

fn client() -> ClientState {
    let mut client = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    client.feed_packet(&schema);
    client
}

fn predicting(client: &mut ClientState) {
    client.predict(ENTITY, vec![(SmolStr::new("x"), FieldRule::default())]);
}

/// The prediction and what would be drawn, without easing anything in.
fn x(client: &mut ClientState) -> f32 {
    let mut out = Vec::new();
    client.predicted_view(0.0, 1e-9, step, &mut out);
    client.predicted().unwrap()[0]
}

#[test]
fn commands_show_at_once_and_acknowledged_ones_are_not_applied_twice() {
    let mut client = client();
    state(&mut client, 10.0);
    predicting(&mut client);
    assert_eq!(x(&mut client), 10.0);

    for distance in [1, 2, 3] {
        client.predicted_command(&[distance], step).unwrap();
    }
    assert_eq!(x(&mut client), 16.0);

    // The state of the first two arrives; their acknowledgement follows it.
    state(&mut client, 13.0);
    assert_eq!(x(&mut client), 16.0, "not before the acknowledgement");
    ack(&mut client, 2);
    assert_eq!(x(&mut client), 16.0);
    // A host reading late finds the state already further on.
    state(&mut client, 16.0);
    assert_eq!(x(&mut client), 16.0);
    ack(&mut client, 3);
    assert_eq!(x(&mut client), 16.0);
}

#[test]
fn a_server_that_disagrees_wins_and_is_eased_in() {
    let mut client = client();
    state(&mut client, 0.0);
    predicting(&mut client);
    for _ in 0..4 {
        client.predicted_command(&[5], step).unwrap();
    }
    // A wall the client does not know of: two commands got it only to 4.
    state(&mut client, 4.0);
    ack(&mut client, 2);

    let mut drawn = Vec::new();
    assert!(client.predicted_view(0.0, 10.0, step, &mut drawn));
    assert_eq!(client.predicted(), Some(&[14.0][..]), "4 plus two commands");
    assert_eq!(drawn, [20.0], "still where it was drawn");
    client.predicted_view(0.1, 10.0, step, &mut drawn);
    assert!((drawn[0] - (14.0 + 6.0 * (-1.0f32).exp())).abs() < 1e-4);
    client.predicted_view(10.0, 10.0, step, &mut drawn);
    assert_eq!(drawn, [14.0]);
}

#[test]
fn without_pending_commands_the_state_is_followed() {
    let mut client = client();
    predicting(&mut client);
    assert_eq!(client.predicted(), None, "not seen yet");
    state(&mut client, 2.0);
    assert_eq!(x(&mut client), 2.0);
    // Pushed by something else while the player does nothing.
    state(&mut client, 8.0);
    assert_eq!(x(&mut client), 8.0);

    client.stop_predicting();
    assert_eq!(client.predicted(), None);
}

#[test]
fn a_new_connection_starts_again_from_the_server() {
    let mut client = client();
    state(&mut client, 0.0);
    predicting(&mut client);
    client.predicted_command(&[9], step).unwrap();
    client.begin_resync();
    assert_eq!(x(&mut client), 9.0, "kept while the state is away");
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x");
    client.feed_packet(&schema);
    state(&mut client, 1.0);
    assert_eq!(x(&mut client), 1.0);
}

#[test]
fn large_corrections_snap_and_angles_take_the_short_way() {
    let rules = vec![
        (
            SmolStr::new("x"),
            FieldRule {
                blend: Blend::Linear,
                snap: 50.0,
            },
        ),
        (
            SmolStr::new("angle"),
            FieldRule {
                blend: Blend::Angle { turn: 360.0 },
                snap: 0.0,
            },
        ),
    ];
    let mut predictor = Predictor::new(1, rules);
    predictor.capture(&[0.0, 359.0]);
    predictor.correct(&[200.0, 1.0]);
    let mut drawn = Vec::new();
    predictor.view(0.0, 1e-9, &mut drawn);
    assert_eq!(drawn[0], 200.0, "a teleport");
    // Two degrees behind, not 358 ahead.
    assert!((drawn[1] - -1.0).abs() < 1e-4, "{}", drawn[1]);
    predictor.view(0.0, 0.0, &mut drawn);
    assert_eq!(drawn, [200.0, 1.0], "no easing asked for");
}

#[test]
fn a_view_between_ticks_moves_from_the_last_prediction_to_the_new_one() {
    let rule = FieldRule {
        blend: Blend::Linear,
        snap: 50.0,
    };
    let angle = FieldRule {
        blend: Blend::Angle { turn: 360.0 },
        snap: 0.0,
    };
    let mut predictor = Predictor::new(
        ENTITY,
        vec![(SmolStr::new("x"), rule), (SmolStr::new("aim"), angle)],
    );
    predictor.capture(&[0.0, 350.0]);
    let mut out = Vec::new();
    let mut view = |predictor: &mut Predictor, part| {
        predictor.view_between(0.0, 1e-9, part, &mut out);
        out.clone()
    };
    predictor.advance(&[10.0, 10.0]);
    assert_eq!(view(&mut predictor, 0.0), [0.0, -10.0 + 0.0]);
    assert_eq!(view(&mut predictor, 0.5), [5.0, 0.0]);
    assert_eq!(view(&mut predictor, 1.0), [10.0, 10.0]);
    assert_eq!(view(&mut predictor, 7.0), [10.0, 10.0]);

    // A correction moves neither end of the step on screen at once.
    predictor.correct(&[8.0, 10.0]);
    assert_eq!(view(&mut predictor, 0.0)[0], 0.0);
    assert_eq!(view(&mut predictor, 1.0)[0], 10.0);
    // A teleport shows at once, wherever in the tick.
    predictor.correct(&[500.0, 10.0]);
    assert_eq!(view(&mut predictor, 0.0)[0], 500.0);
    assert_eq!(view(&mut predictor, 1.0)[0], 500.0);
}

#[test]
fn flags_and_wide_numbers_are_predicted_as_numbers() {
    // fields: 0 = x (f32), 1 = on (bool), 2 = hp (f64)
    let mut client = ClientState::new();
    let mut schema = vec![TAG_SCHEMA];
    schema.extend_from_slice(b"0:2:x,1:3:on,2:8:hp");
    client.feed_packet(&schema);
    let mut packet = vec![TAG_STATE];
    // OP_UPSERT, entity, field, kind, value ...
    packet.extend_from_slice(&[OP_UPSERT, ENTITY as u8, 0, 0, 0, 0, 2]);
    packet.extend_from_slice(&1.5f32.to_le_bytes());
    packet.extend_from_slice(&[OP_UPSERT, ENTITY as u8, 0, 0, 0, 1, 3, 1]);
    packet.extend_from_slice(&[OP_UPSERT, ENTITY as u8, 0, 0, 0, 2, 8]);
    packet.extend_from_slice(&75.0f64.to_le_bytes());
    client.feed_packet(&packet);
    client.predict(
        ENTITY,
        ["x", "on", "hp"].map(|f| (SmolStr::new(f), FieldRule::default())).to_vec(),
    );
    assert_eq!(client.predicted(), Some(&[1.5, 1.0, 75.0][..]));
}
