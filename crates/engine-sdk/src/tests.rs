use super::*;

#[test]
fn envelope_roundtrips_state_and_named_messages() {
    let state = encode_state(b"pos:1,2");
    assert_eq!(decode_envelope(&state), Some(Envelope::State(b"pos:1,2")));

    let msg = encode_message("hit", b"dmg:25");
    assert_eq!(
        decode_envelope(&msg),
        Some(Envelope::Message {
            msg_type: "hit",
            payload: b"dmg:25",
        })
    );
    assert_eq!(decode_envelope(&[0x99]), None);
}

#[test]
fn plugin_set_dispatches_and_consumes_messages() {
    struct MuteChatPlugin {
        ticks: u32,
    }
    impl RoomPlugin for MuteChatPlugin {
        fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
            self.ticks += 1;
        }
        fn on_message(
            &mut self,
            _ctx: &RoomContext,
            _player_id: i32,
            msg_type: &str,
            _payload: &[u8],
        ) -> bool {
            msg_type == "chat"
        }
    }

    let mut set = PluginSet::new();
    set.add(MuteChatPlugin { ticks: 0 });
    assert_eq!(set.len(), 1);
    let ctx = RoomContext;
    set.dispatch_tick(&ctx, 1, 0.016);
    assert!(set.dispatch_message(&ctx, 1, "chat", b"hi"));
    assert!(!set.dispatch_message(&ctx, 1, "move", b"1,0"));
}

#[test]
fn queue_room_forms_matches_by_size_and_timeout() {
    let mut q = QueueRoom::new(2, 100);
    let ctx = RoomContext;
    q.on_join(&ctx, 1);
    assert!(q.drain_matches().is_empty());

    q.on_join(&ctx, 2);
    let matches = q.drain_matches();
    assert_eq!(matches, vec![vec![1, 2]]);
    assert!(q.queue.is_empty());

    // Single player waiting past max_wait_ticks triggers backfill match
    q.current_tick = 10;
    q.on_join(&ctx, 3);
    q.current_tick = 110;
    assert_eq!(q.drain_matches(), vec![vec![3]]);
}

#[test]
fn lobby_room_upserts_removes_and_encodes_listings() {
    let mut lobby = LobbyRoom::default();
    lobby.upsert_room("arena_1", 3, 10);
    lobby.upsert_room("arena_1", 4, 10);
    lobby.upsert_room("arena_2", 1, 8);
    assert_eq!(lobby.listings.len(), 2);
    assert_eq!(lobby.listings[0].players, 4);

    let encoded = lobby.encode_listings();
    assert!(encoded.len() > 16);
    assert!(lobby.remove_room("arena_1"));
    assert_eq!(lobby.listings.len(), 1);
}

#[test]
fn typed_postcard_and_bytemuck_codecs_roundtrip() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct HitEvent {
        target: i32,
        dmg: u16,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
    struct Vec2Pod {
        x: f32,
        y: f32,
    }

    let encoded = postcard::to_allocvec(&HitEvent { target: 7, dmg: 25 }).unwrap();
    let ctx = RoomContext;
    let decoded: HitEvent = ctx.net().decode(&encoded).unwrap();
    assert_eq!(decoded, HitEvent { target: 7, dmg: 25 });

    let pos = Vec2Pod { x: 3.5, y: -1.25 };
    let raw = bytes_of(&pos);
    assert_eq!(raw.len(), 8);
    assert_eq!(*from_bytes::<Vec2Pod>(raw), pos);
}
