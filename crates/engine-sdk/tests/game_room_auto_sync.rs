use engine_sdk::{
    AutoSync, Client, GameRoom, JoinOptions, RoomContext, StateSync, StateTracker, Syncable,
    game_room,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct ProbeState {
    pub score: i32,
}

#[derive(Default, AutoSync)]
struct AutoRoom {
    #[sync]
    state: StateTracker<ProbeState>,
}

static AUTO_SYNC_HOOK_CALLS: AtomicUsize = AtomicUsize::new(0);

#[game_room]
impl GameRoom for AutoRoom {
    type Options = JoinOptions;

    fn on_join(&mut self, _ctx: &RoomContext, _client: Client, _options: JoinOptions) {
        self.state.state.score = 10;
    }

    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
        self.state.state.score += 5;
    }

    fn auto_sync(&mut self, _ctx: &RoomContext) {
        AUTO_SYNC_HOOK_CALLS.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn game_room_auto_syncs_join_tick_and_reconnect() {
    on_join(1);

    // on_tick automatically calls sync_all alongside GameRoom::auto_sync
    AUTO_SYNC_HOOK_CALLS.store(0, Ordering::SeqCst);
    on_tick(1, 0.016);
    assert_eq!(AUTO_SYNC_HOOK_CALLS.load(Ordering::SeqCst), 1);

    // Because on_tick already ran sync_all, StateTracker has no pending dirty fields.
    __cyg_with_room(|r| {
        assert!(
            !r.state.flush_to(&RoomContext.net()),
            "on_tick should have auto-synced state"
        );
        // Manual sync_all after auto-sync is a harmless no-op.
        r.sync_all(&RoomContext);
        r.snapshot_all(&RoomContext, Client::new(1));
    });

    on_reconnect(1);
}
