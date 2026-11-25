//! Shared CYG client core for Web (WASM) and native game engines (Godot, Unity, Unreal, C/C++).

pub mod core;
pub mod ffi;

pub use core::{ClientEvent, ClientState, EntityValue, FieldMeta};

#[cfg(test)]
mod tests;
