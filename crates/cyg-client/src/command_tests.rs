use engine_webrtc_protocol::decode_commands;

use crate::core::{ClientEvent, ClientState, TAG_COMMAND_ACK};

fn numbers(frame: &[u8]) -> Vec<u32> {
    assert_eq!(frame[0], 11, "a command frame");
    assert_eq!(frame[1], 0, "unreliable");
    let commands = decode_commands(&frame[8..]).unwrap();
    commands.iter().map(|&(number, _)| number).collect()
}

fn ack(client: &mut ClientState, number: u32, tick: u32) {
    let mut payload = vec![TAG_COMMAND_ACK];
    payload.extend_from_slice(&number.to_le_bytes());
    payload.extend_from_slice(&tick.to_le_bytes());
    client.feed_packet(&payload);
}

fn pending(client: &ClientState) -> Vec<u32> {
    client
        .pending_commands()
        .map(|(number, _)| number)
        .collect()
}

#[test]
fn each_frame_repeats_the_unacknowledged_commands() {
    let mut client = ClientState::new();
    client.set_command_redundancy(3);
    assert_eq!(numbers(&client.command(b"a").unwrap()), [1]);
    assert_eq!(numbers(&client.command(b"b").unwrap()), [1, 2]);
    assert_eq!(numbers(&client.command(b"c").unwrap()), [1, 2, 3]);
    let frame = client.command(b"d").unwrap();
    assert_eq!(numbers(&frame), [2, 3, 4]);
    assert_eq!(decode_commands(&frame[8..]).unwrap()[2].1, b"d");

    ack(&mut client, 3, 70);
    assert_eq!(client.command_ack(), Some((3, 70)));
    assert_eq!(
        client.pop_event(),
        Some(ClientEvent::CommandAck {
            number: 3,
            tick: 70
        })
    );
    assert_eq!(pending(&client), [4]);
    assert_eq!(numbers(&client.command(b"e").unwrap()), [4, 5]);
}

#[test]
fn stale_and_impossible_acknowledgements_are_ignored() {
    let mut client = ClientState::new();
    for _ in 0..5 {
        client.command(b"x");
    }
    ack(&mut client, 4, 10);
    ack(&mut client, 2, 11);
    ack(&mut client, 99, 12);
    assert_eq!(client.command_ack(), Some((4, 10)));
    assert_eq!(pending(&client), [5]);
}

#[test]
fn the_backlog_and_command_size_are_bounded() {
    let mut client = ClientState::new();
    assert!(client.command(&[0; 129]).is_none());
    assert_eq!(client.last_command(), 0, "not counted");
    for _ in 0..300 {
        client.command(&[1; 128]);
    }
    assert_eq!(pending(&client).len(), 128);
    assert_eq!(pending(&client)[0], 173);
    client.set_command_redundancy(100);
    let frame = client.command(&[1; 128]).unwrap();
    assert_eq!(numbers(&frame).len(), 8);
    assert!(frame.len() <= 1_200, "{} bytes", frame.len());
}

#[test]
fn a_new_connection_drops_the_backlog_but_keeps_counting() {
    let mut client = ClientState::new();
    client.command(b"a");
    client.command(b"b");
    client.begin_resync();
    assert_eq!(pending(&client), [] as [u32; 0]);
    assert_eq!(client.command_ack(), None);
    assert_eq!(numbers(&client.command(b"c").unwrap()), [3]);
}
