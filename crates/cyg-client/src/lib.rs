//! Shared CYG client core for Web (WASM) and native game engines (Godot, Unity, Unreal, C/C++).

pub mod changes;
pub mod clock;
pub mod core;
pub mod drift;
pub mod ffi;
pub mod interpolation;
pub mod matchmake;
#[cfg(not(target_arch = "wasm32"))]
pub mod net;
pub mod predicted_events;
pub mod prediction;
pub mod predictor;
pub mod session;
pub mod sim_reconciler;
pub mod spawns;
#[cfg(all(not(target_arch = "wasm32"), feature = "ws"))]
pub mod websocket;

pub use core::{ClientEvent, ClientState, Collection, EntityValue, FieldMeta, MAX_WORLD_BYTES};
pub use drift::{Drift, DriftStatus};
pub use predicted_events::{DEFAULT_GRACE_TICKS, PredictedEventEntry, PredictedEventStore};
pub use prediction::{EntitySnapshot, InterpBuffer, PredictedInput, PredictionState};
pub use session::*;
pub use sim_reconciler::{MAX_SIM_FIELDS, SimBinding, SimReconciler};
pub use spawns::{SpawnEntry, SpawnStore};

#[cfg(test)]
mod changes_tests;
#[cfg(test)]
mod clock_tests;
#[cfg(test)]
mod command_tests;
#[cfg(test)]
mod drift_tests;
#[cfg(test)]
mod encode_tests;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod interpolation_tests;
#[cfg(test)]
mod matchmake_tests;
#[cfg(test)]
mod predicted_events_tests;
#[cfg(test)]
mod predictor_tests;
#[cfg(test)]
mod reconcile_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod sim_reconciler_tests;
#[cfg(test)]
mod spawns_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timed_tests;
#[cfg(test)]
mod world_tests;
