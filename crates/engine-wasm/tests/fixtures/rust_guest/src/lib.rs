//! Minimal Rust room used by `engine-wasm` tests.

use engine_sdk::{GameRoom, HitShape, Impact, RoomContext, export_game_room};

#[derive(Default)]
struct Room;

impl GameRoom for Room {
    fn on_auth(&mut self, ctx: &RoomContext, player_id: i32) -> bool {
        ctx.join_option(player_id, "name").as_deref() != Some("forbidden")
    }

    fn on_webhook(&mut self, ctx: &RoomContext, request_id: i32, status: i32, body: &[u8]) {
        let mut out = vec![request_id as u8, status as u8];
        out.extend_from_slice(body);
        ctx.net().broadcast(&out);
    }

    fn on_drop(&mut self, ctx: &RoomContext, player_id: i32) {
        ctx.allow_reconnection(player_id, 15);
    }

    fn on_input(&mut self, ctx: &RoomContext, _player_id: i32, payload: &[u8]) {
        if payload == b"range" {
            ctx.net().broadcast(range(ctx).as_bytes());
            return;
        }
        ctx.net().broadcast(payload);
        // Exercises the random import.
        let _ = ctx.rand();
    }
}

/// Two balls either side of the origin, a wall before the left one, and what
/// rays, a ball and blasts meet, written out as text.
fn range(ctx: &RoomContext) -> String {
    for (id, x) in [(10, 5.0), (11, -3.0)] {
        ctx.rewind_record(id, x, 0.0, 0.0);
        let ball = HitShape::Sphere {
            center: [0.0; 3],
            radius: 1.0,
        };
        ctx.add_hitbox(id, 7, ball);
    }
    let wall = HitShape::Box {
        center: [-1.5, 0.0, 0.0],
        half: [0.1, 2.0, 2.0],
    };
    ctx.add_wall(wall, [0.0, 0.0, 0.0, 1.0]);

    let met = |x: f32, radius: f32| match ctx.rewind_sweep(0, [0.0; 3], [x, 0.0, 0.0], 100.0, radius, -1)
    {
        Some(Impact::Entity(hit)) => format!("{}:{}@{:.1}", hit.entity_id, hit.part, hit.distance),
        Some(Impact::Wall { distance, point }) => format!("wall@{distance:.1}/{:.1}", point[0]),
        None => "nothing".into(),
    };
    let blast = |shield: bool| {
        ctx.rewind_blast(0, [0.0; 3], 10.0, -1, shield)
            .iter()
            .map(|hit| format!("{}@{:.1}", hit.entity_id, hit.distance))
            .collect::<Vec<_>>()
            .join(",")
    };
    let before = [met(1.0, 0.0), met(1.0, 0.5), met(-1.0, 0.0), blast(true), blast(false)];
    let ray = ctx.rewind_raycast(0, [0.0; 3], [-1.0, 0.0, 0.0], 100.0, -1);
    ctx.clear_walls();
    format!("{} ray={} cleared={}", before.join(" "), ray.is_some(), met(-1.0, 0.0))
}

export_game_room!(Room);
