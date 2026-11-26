//! Regression tests for review findings in the Rust guest SDK.

use crate::{GameRoom, MapTracker, RoomContext, StateSync, define_state, schema_descriptor};

define_state! {
    pub struct Hero {
        pub hp: i32 => reliable,
        pub x: f32 => unreliable,
        pub name: String => reliable,
    }
}

define_state! {
    pub struct Door {
        pub open: bool => reliable,
        pub x: f32 => reliable,
    }
}

fn client_with_schema() -> cyg_client::ClientState {
    let mut client = cyg_client::ClientState::new();
    let mut schema = vec![0x04];
    schema.extend_from_slice(schema_descriptor().as_bytes());
    client.feed_packet(&schema);
    client
}

fn feed_state(client: &mut cyg_client::ClientState, ops: &[u8]) {
    let mut packet = vec![0x01];
    packet.extend_from_slice(ops);
    client.feed_packet(&packet);
}

#[test]
fn rust_state_patches_decode_in_cyg_client() {
    let mut heroes = MapTracker::<Hero>::new();
    let mut doors = MapTracker::<Door>::new();
    heroes.insert(
        7,
        Hero {
            hp: 90,
            x: 1.5,
            name: "ana".into(),
        },
    );
    doors.insert(9, Door { open: true, x: 4.0 });
    let hero_add = heroes.take_split().reliable.expect("hero add");
    let door_add = doors.take_split().reliable.expect("door add");

    let mut client = client_with_schema();
    feed_state(&mut client, &hero_add);
    feed_state(&mut client, &door_add);
    assert_eq!(client.get_i32(7, "hp"), Some(90));
    assert_eq!(client.get_f32(7, "x"), Some(1.5));
    assert_eq!(client.get_str(7, "name"), Some("ana"));
    // A second type reusing the field name `x` stays independent.
    assert_eq!(client.get_f32(9, "x"), Some(4.0));
    assert_eq!(client.get_bool(9, "open"), Some(true));

    heroes.get_mut(7).unwrap().x = 2.5;
    let moved = heroes.take_split().unreliable.expect("movement");
    feed_state(&mut client, &moved);
    assert_eq!(client.get_f32(7, "x"), Some(2.5));

    heroes.remove(7);
    let removed = heroes.take_split().reliable.expect("removal");
    feed_state(&mut client, &removed);
    assert_eq!(client.entity_count(), 1);
}

#[test]
fn descriptor_ids_are_unique_across_state_types() {
    Hero::register();
    Door::register();
    let descriptor = schema_descriptor();
    let ids: Vec<&str> = descriptor
        .split(',')
        .map(|part| part.split(':').next().unwrap())
        .collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(ids.len(), unique.len(), "duplicate field id in {descriptor}");
}

#[derive(Default)]
struct DropProbe;

static DROPPED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static RECONNECTED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

impl GameRoom for DropProbe {
    fn on_drop(&mut self, ctx: &RoomContext, player_id: i32) {
        ctx.allow_reconnection(player_id, 15);
        DROPPED.store(player_id, std::sync::atomic::Ordering::SeqCst);
    }

    fn on_reconnect(&mut self, _ctx: &RoomContext, player_id: i32) {
        RECONNECTED.store(player_id, std::sync::atomic::Ordering::SeqCst);
    }
}

mod exported {
    use super::DropProbe;
    crate::export_game_room!(DropProbe);
}

#[test]
fn export_macro_provides_drop_and_reconnect_hooks() {
    exported::on_drop(4);
    exported::on_reconnect(5);
    assert_eq!(DROPPED.load(std::sync::atomic::Ordering::SeqCst), 4);
    assert_eq!(RECONNECTED.load(std::sync::atomic::Ordering::SeqCst), 5);
}
