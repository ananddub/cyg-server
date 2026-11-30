//! DHAT zero-allocation verification for `engine-sdk` hot paths:
//! 1. `MapTracker::flush` (with `OnceLock` field IDs + scratch buffer reuse)
//! 2. `RoomClock::tick` (with `SmallVec` + `next_due_ms` fast path)
//! 3. `NetCtx::send_typed`, `sync_to`, `send_pod`, `decode_pod`

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use engine_sdk::{
    AutoSync, Client, Deserialize, MapTracker, Pod, Private, PrivateMap, RoomClock, RoomContext,
    Serialize, StateSync, StateTracker, StateView, Zeroable,
};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, StateSync)]
#[sync(view_entity)]
pub struct SecretDhatHero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, StateSync)]
pub struct DhatHero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    #[sync(unreliable)]
    pub y: f32,
    pub name: String,
    pub secret_mana: Private<i32>,
}

#[derive(Serialize)]
struct TypedCmd {
    dx: f32,
    dy: f32,
    buttons: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodCmd {
    dx: f32,
    dy: f32,
    buttons: u32,
}

#[test]
fn dhat_zero_alloc_engine_sdk_hot_paths() {
    let _profiler = dhat::Profiler::builder().testing().build();

    let ctx = RoomContext;
    let net = ctx.net();

    // 1. Setup MapTracker with 16 entities + String field
    let mut map = MapTracker::<DhatHero>::new();
    for id in 0..16i32 {
        map.insert(
            id,
            DhatHero {
                hp: 100,
                x: id as f32,
                y: 0.0,
                name: format!("hero-{id}"),
                secret_mana: Private::for_id(id + 1, 50),
            },
        );
    }
    // Warmup: initial add snapshot + one dirty tick to size scratch buffers & OnceLock IDs
    assert!(map.flush(&net));
    for id in 0..16i32 {
        let h = map.get_mut(id).unwrap();
        h.x += 1.0;
        *h.secret_mana += 1;
    }
    assert!(map.flush(&net));

    // 1b. Setup StateTracker + PrivateMap + #[derive(AutoSync)] room
    #[derive(AutoSync)]
    struct DhatRoom {
        #[sync]
        hero: StateTracker<DhatHero>,
        #[sync]
        hands: PrivateMap<DhatHero>,
    }
    let c1 = Client::new(1);
    let mut room = DhatRoom {
        hero: StateTracker::new(DhatHero {
            hp: 100,
            x: 0.0,
            y: 0.0,
            name: String::from("boss-0"),
            secret_mana: Private::new(c1, 500),
        }),
        hands: PrivateMap::new(),
    };
    room.hands.insert(
        c1,
        DhatHero {
            hp: 10,
            x: 0.0,
            y: 0.0,
            name: String::from("hand-1"),
            secret_mana: Private::new(c1, 42),
        },
    );
    // Warmup all scratch buffers (public + private)
    room.sync_all(&ctx);
    room.hero.state.hp = 101;
    room.hero.state.x = 1.0;
    *room.hero.state.secret_mana = 501;
    room.hands.get_mut(c1).unwrap().hp = 11;
    room.sync_all(&ctx);

    // 1c. Setup secret MapTracker<SecretDhatHero> + StateView (16 entities, 4 clients)
    let mut secret_map = MapTracker::<SecretDhatHero>::new();
    let mut secret_view = StateView::new();
    for id in 0..16i32 {
        secret_map.insert(id, SecretDhatHero { hp: 100, x: id as f32 });
    }
    for pid in 1..=4i32 {
        for id in 0..8i32 {
            secret_view.show(Client::new(pid), id + pid);
        }
    }
    assert!(secret_map.flush_with_view(&net, &mut secret_view));
    for id in 0..16i32 {
        secret_map.get_mut(id).unwrap().x += 1.0;
    }
    assert!(secret_map.flush_with_view(&net, &mut secret_view));

    // 2. Setup RoomClock with 4 interval timers
    let mut clock_hits = 0u64;
    let mut clock = RoomClock::<u64>::new();
    for i in 1..=4 {
        clock.set_interval((i as f64) * 1000.0, |h, _| *h += 1);
    }
    clock.tick(&mut clock_hits, &ctx, 16.0);

    let typed_cmd = TypedCmd {
        dx: 1.0,
        dy: -0.5,
        buttons: 3,
    };
    let pod_cmd = PodCmd {
        dx: 1.0,
        dy: -0.5,
        buttons: 3,
    };
    let raw_pod = [0u8; 12];
    let raw_state = [1u8; 32];

    // ─── Measure steady-state hot-path allocations ──────────────────────────
    let before = dhat::HeapStats::get();

    for tick in 2..=10_001i32 {
        // Mutate unreliable float on all 16 entities + flush
        for id in 0..16i32 {
            let h = map.get_mut(id).unwrap();
            h.x = tick as f32 + id as f32;
            *h.secret_mana = tick + id;
        }
        assert!(map.flush(&net));

        // Mutate reliable + unreliable + Private<i32> + PrivateMap and flush via #[derive(AutoSync)]
        room.hero.state.hp = tick;
        room.hero.state.x = tick as f32 * 0.5;
        *room.hero.state.secret_mana = tick;
        room.hands.get_mut(c1).unwrap().hp = tick;
        room.sync_all(&ctx);

        // Mutate secret MapTracker + flush_with_view (zero-alloc steady state)
        for id in 0..16i32 {
            secret_map.get_mut(id).unwrap().x = tick as f32 + id as f32;
        }
        assert!(secret_map.flush_with_view(&net, &mut secret_view));

        // Advance RoomClock (fires intervals every 1000..4000ms across 160,000ms)
        clock.tick(&mut clock_hits, &ctx, 16.0);

        // Stack-encoded typed message + zero-copy Pod send/decode + stack sync_to
        net.send_typed(1, "move", &typed_cmd);
        net.send_pod(1, false, &pod_cmd);
        let _ = net.decode_pod::<PodCmd>(&raw_pod);
        net.sync_to(1, false, &raw_state);
    }

    let after = dhat::HeapStats::get();
    let alloc_blocks = after.total_blocks - before.total_blocks;
    let alloc_bytes = after.total_bytes - before.total_bytes;

    assert!(clock_hits > 300, "expected intervals to fire across 10k ticks");
    eprintln!("dhat 10k ticks: alloc_blocks={alloc_blocks}, alloc_bytes={alloc_bytes}");
    dhat::assert_eq!(
        alloc_blocks,
        0,
        "expected 0 heap allocations in 10k ticks of engine-sdk hot paths, got {alloc_blocks} blocks ({alloc_bytes} bytes)"
    );
    dhat::assert_eq!(
        alloc_bytes,
        0,
        "expected 0 heap bytes in 10k ticks of engine-sdk hot paths, got {alloc_bytes} bytes"
    );
}
