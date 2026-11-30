//! World-aware prediction fixture for `room.predictWasm(..., { world })`: a 3-argument
//! `#[predict_step]` reading a frozen `&World` (server time, a start gate, cars).

use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};

#[derive(Default, PredictState)]
struct Hero {
    x: f32,
    score: f32,
}

/// Same wire format as `rust_guest`'s `Input` (`[0][dx][dy]`, `[1]`, `[2]`).
#[derive(PredictInput)]
#[allow(dead_code)]
enum Action {
    Move { dx: f32, dy: f32 },
    Jump,
    Dash,
}

#[derive(Default, PredictWorld)]
struct Car {
    id: u32,
    x: f32,
    vx: f32,
}

#[derive(Default, PredictWorld)]
struct World {
    server_time: f64,
    go_at: f64,
    #[predict_world(max = 4)]
    cars: Vec<Car>,
}

/// `Move` only counts once the race has started and is boosted by the first car's
/// speed; `Dash` scores one point per car on the track.
#[predict_step]
fn step(hero: &mut Hero, action: &Action, world: &World) {
    match action {
        Action::Move { dx, .. } => {
            if world.server_time >= world.go_at {
                hero.x += dx * (1.0 + world.cars.first().map_or(0.0, |c| c.vx));
            }
        }
        Action::Jump => {}
        Action::Dash => hero.score += world.cars.len() as f32,
    }
}
