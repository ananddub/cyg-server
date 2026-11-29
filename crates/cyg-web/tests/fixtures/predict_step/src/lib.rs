//! Browser-side prediction fixture for `room.predictWasm(...)`, written with
//! `#[derive(PredictState)]`, `#[derive(PredictInput)]`, and `#[predict_step]`.

use cyg_shared_engine::{PredictInput, PredictState, predict_step};

/// The predicted entity: JS lists its fields as `["x"]`.
#[derive(Default, PredictState)]
struct Hero {
    x: f32,
}

/// Typed enum commands matching `rust_guest`'s `Input::Move` wire format (`[0][dx: f32][dy: f32]`).
#[derive(PredictInput)]
#[allow(dead_code)]
enum Action {
    Move { dx: f32, dy: f32 },
    Jump,
    Dash,
}

#[predict_step]
fn step(hero: &mut Hero, action: &Action) {
    match action {
        Action::Move { dx, dy: _ } => hero.x += dx,
        Action::Jump => {}
        Action::Dash => hero.x += 5.0,
    }
}
