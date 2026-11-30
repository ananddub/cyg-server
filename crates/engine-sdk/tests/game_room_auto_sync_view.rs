use engine_sdk::{
    AutoSync, Client, GameRoom, JoinOptions, MapTracker, RoomContext, StateSync, StateView,
    game_room,
};

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct ViewProbeEntity {
    pub public_hp: i32,
    #[sync(view)]
    pub secret_hand: i32,
}

#[derive(Default, AutoSync)]
struct ViewAutoRoom {
    #[sync]
    entities: MapTracker<ViewProbeEntity>,
    #[view]
    view: StateView,
}

#[game_room]
impl GameRoom for ViewAutoRoom {
    type Options = JoinOptions;

    fn on_join(&mut self, _ctx: &RoomContext, _client: Client, _options: JoinOptions) {
        if self.entities.get(1).is_none() {
            self.entities.insert(
                1,
                ViewProbeEntity {
                    public_hp: 100,
                    secret_hand: 42,
                },
            );
            self.view.allow(Client::new(1), 1);
        }
    }

    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
        if let Some(e) = self.entities.get_mut(1) {
            e.secret_hand = 99;
        }
    }
}

#[test]
fn game_room_auto_sync_preserves_state_view() {
    on_join(1);
    on_join(2);
    on_tick(1, 0.016);

    // on_tick's auto sync_all drained both the shared and the view-filtered
    // dirty state, including the `secret_hand = 99` mutation made in on_tick.
    __cyg_with_room(|r| {
        let net = RoomContext.net();
        assert!(
            !r.entities.flush_with_view(&net, &mut r.view),
            "on_tick should have auto-synced view-filtered state"
        );
        assert!(r.view.has(Client::new(1), 1));
        assert!(!r.view.has(Client::new(2), 1));
        assert_eq!(r.entities.get(1).unwrap().secret_hand, 99);
    });

    // Reconnect hooks snapshot with the view without disturbing it or panicking.
    on_reconnect(1);
    on_reconnect(2);
    __cyg_with_room(|r| {
        assert!(r.view.has(Client::new(1), 1));
        assert!(!r.view.has(Client::new(2), 1));
    });
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct SecretProbeEntity {
    pub hp: i32,
    #[sync(view)]
    pub hand: i32,
}

#[derive(Default, AutoSync)]
struct SecretViewAutoRoom {
    #[sync]
    entities: MapTracker<SecretProbeEntity>,
    #[view]
    view: StateView,
}

#[test]
fn auto_sync_with_view_entity_gates_join_tick_and_reconnect() {
    let ctx = RoomContext;
    let net = ctx.net();
    let mut room = SecretViewAutoRoom::default();
    let c1 = Client::new(1);
    let c2 = Client::new(2);

    room.entities.insert(
        42,
        SecretProbeEntity {
            hp: 100,
            hand: 7,
        },
    );
    room.view.show(c1, 42);
    room.view.allow(c1, 42);

    assert!(!room.entities.snapshot_for_client(&room.view, 1).is_empty());
    assert!(room.entities.snapshot_for_client(&room.view, 2).is_empty());

    room.snapshot_all(&ctx, c1);
    room.snapshot_all(&ctx, c2);

    room.entities.get_mut(42).unwrap().hp = 88;
    room.sync_all(&ctx);
    assert!(!room.entities.flush_with_view(&net, &mut room.view));
    assert!(room.view.is_visible(c1, 42));
    assert!(!room.view.is_visible(c2, 42));

    room.view.hide(c1, 42);
    assert!(!room.view.is_visible(c1, 42));
    assert!(!room.view.has(c1, 42));
    assert!(room.entities.snapshot_for_client(&room.view, 1).is_empty());

    room.view.remove_client(c1);
    room.view.remove_client(c2);
}
