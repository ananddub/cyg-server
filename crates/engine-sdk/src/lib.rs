//! CYG Game Server Guest SDK (`engine-sdk`) for building Core WASM rooms (`wasm32-unknown-unknown`).

pub mod abi;
pub mod ctx;
pub mod envelope;
pub mod macros;
pub mod plugins;
pub mod room;
pub mod state;

pub use abi::{
    HitShape, Impact, MAX_BLAST_HITS, RewindHit,
    RayHit, abi_version, broadcast, finish_match, host_random_u32, host_send_delta, kick_player,
    nav_find_path, physics_raycast, physics_spawn_body, physics_step, physics3d_raycast,
    physics3d_spawn_body, physics3d_step, room_id, send_to, spatial_nearest_count, spatial_remove,
    spatial_upsert, spatial3d_nearest_count, spatial3d_remove, spatial3d_upsert,
};
pub use engine_constants::wasm::WASM_ABI_VERSION;
pub use bytemuck::{Pod, Zeroable, bytes_of, from_bytes};
pub use ctx::{
    NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, RoomContext, Spatial2dCtx, Spatial3dCtx, VoiceCtx,
};
pub use envelope::{Envelope, decode_envelope, encode_message, encode_state, encode_state_timed};
pub use plugins::{LobbyListing, LobbyRoom, PluginSet, QueueRoom, QueuedPlayer, RelayRoom, RoomPlugin};
pub use postcard;
pub use room::GameRoom;
pub use serde::{Deserialize, Serialize};
pub use state::{
    MapTracker, OP_REMOVE, OP_UPSERT, SplitPatch, StateSync, StateTracker, SyncField,
    schema_descriptor,
};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
