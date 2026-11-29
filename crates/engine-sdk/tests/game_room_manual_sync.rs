use engine_sdk::{
    AutoSync, Client, GameRoom, JoinOptions, RoomContext, StateSync, StateTracker, Syncable,
    game_room,
};

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct ManualProbeState {
    pub score: i32,
}

#[derive(Default, AutoSync)]
struct ManualRoom {
    #[sync]
    state: StateTracker<ManualProbeState>,
}

#[game_room(manual_sync)]
impl GameRoom for ManualRoom {
    type Options = JoinOptions;

    fn on_join(&mut self, _ctx: &RoomContext, _client: Client, _options: JoinOptions) {
        self.state.state.score = 10;
    }

    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
        self.state.state.score += 5;
    }
}

#[test]
fn game_room_manual_sync_skips_automatic_calls() {
    on_join(1);
    on_tick(1, 0.016);
    on_reconnect(1);

    // Because manual_sync skipped auto sync_all, StateTracker still has dirty fields.
    __cyg_with_room(|r| {
        assert!(
            r.state.flush_to(&RoomContext.net()),
            "manual_sync should skip auto sync_all after on_tick"
        );
        // Explicit manual calls still work.
        r.snapshot_all(&RoomContext, Client::new(1));
        r.sync_all(&RoomContext);
        // Duplicate manual call after a manual sync is a harmless no-op.
        assert!(!r.state.flush_to(&RoomContext.net()));
    });
}
