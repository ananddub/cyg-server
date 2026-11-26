//! 3D Spatial Proximity Voice Engine.

pub mod room;
pub mod types;

pub use room::VoiceRoom;
pub use types::{RoutedVoicePacket, VoiceConfig, VoicePacket, VoicePeerId};

#[cfg(test)]
mod tests;
