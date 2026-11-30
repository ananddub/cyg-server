#![allow(unused_imports)]
use cyg_shared_engine::{PredictInput, PredictState, PredictWorld, predict_step};
#[derive(PredictInput)] enum I { A { v: Vec<u8> } }
fn main() {}
