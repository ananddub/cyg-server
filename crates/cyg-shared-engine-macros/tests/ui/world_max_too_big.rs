#![allow(unused_imports)]
use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
#[derive(PredictWorld)] struct W { #[predict_world(max = 65536)] v: Vec<u8> }
fn main() {}
