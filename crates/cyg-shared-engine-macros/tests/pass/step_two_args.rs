use cyg_shared_engine::{PredictInput, PredictState, predict_step};

#[derive(PredictState)]
struct S { v: f32 }

#[derive(PredictInput)]
enum I { Add { n: f32 } }

#[predict_step]
fn step(s: &mut S, i: &I) {
    let I::Add { n } = i;
    s.v += n;
}

fn main() {}
