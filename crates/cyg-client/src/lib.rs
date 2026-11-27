//! Shared CYG client core for Web (WASM) and native game engines (Godot, Unity, Unreal, C/C++).

pub mod changes;
pub mod clock;
pub mod core;
pub mod ffi;
pub mod interpolation;
pub mod matchmake;
#[cfg(not(target_arch = "wasm32"))]
pub mod net;
pub mod prediction;
pub mod predictor;
pub mod session;
#[cfg(all(not(target_arch = "wasm32"), feature = "ws"))]
pub mod websocket;

pub use core::{ClientEvent, ClientState, Collection, EntityValue, FieldMeta};
pub use prediction::{EntitySnapshot, InterpBuffer, PredictedInput, PredictionState};

#[cfg(test)]
mod changes_tests;
#[cfg(test)]
mod clock_tests;
#[cfg(test)]
mod command_tests;
#[cfg(test)]
mod interpolation_tests;
#[cfg(test)]
mod matchmake_tests;
#[cfg(test)]
mod predictor_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod tests;
