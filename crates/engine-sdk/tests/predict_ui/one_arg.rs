use cyg_shared_engine::{PredictInput, PredictState};
use engine_sdk::{self as cyg, CygInput, StateSync};

#[derive(Debug, Clone, PartialEq, Default, StateSync, PredictState)]
pub struct Pos { pub x: f32 }
#[derive(Debug, Clone, Copy, PartialEq, PredictInput, CygInput)]
pub enum Cmd { Go }
#[derive(Default)]
pub struct R;

#[cyg::room(manual_sync)]
impl R {
    #[predict]
    fn step(p: &mut Pos) { p.x += 1.0; }
}
fn main() {}
