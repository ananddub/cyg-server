//! Shared CYG client core for Web (WASM) and native game engines (Godot, Unity, Unreal, C/C++).

pub mod core;
pub mod ffi;
#[cfg(not(target_arch = "wasm32"))]
pub mod net;
pub mod prediction;

pub use core::{ClientEvent, ClientState, EntityValue, FieldMeta};
pub use prediction::{EntitySnapshot, InterpBuffer, PredictedInput, PredictionState};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
