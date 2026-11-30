use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};

#[derive(Default, PredictState)]
struct Hero { x: f32, y: f32 }

#[derive(PredictInput)]
enum Input { Idle, Move { dx: f32, dy: f32 }, Jump(u8, bool) }

#[derive(PredictInput)]
struct Tick { dt: f32 }

#[derive(PredictInput)]
struct Pair(f32, u16);

#[derive(PredictInput)]
struct Unit;

#[derive(Default, PredictWorld)]
struct Car { id: u32, x: f32 }

#[derive(Default, PredictWorld)]
#[predict_world(empty_ok)]
struct World {
    t: f64,
    #[predict_world(max = 8)]
    cars: Vec<Car>,
}

#[predict_step]
fn step(h: &mut Hero, input: &Input, world: &World) {
    if let Input::Move { dx, dy } = input {
        h.x += dx * world.t as f32;
        h.y += dy;
    }
}

fn main() {
    use cyg_shared_engine::PredictState as _;
    assert_eq!(Hero::FIELDS, &["x", "y"]);
    assert!(<Input as PredictInput>::decode(&[]).is_none());
    assert!(<Input as PredictInput>::decode(&[9]).is_none());
    assert!(matches!(<Input as PredictInput>::decode(&[0]), Some(Input::Idle)));
    let _ = (<Tick as PredictInput>::decode(&[]), <Pair as PredictInput>::decode(&[]), <Unit as PredictInput>::decode(&[]));
}
