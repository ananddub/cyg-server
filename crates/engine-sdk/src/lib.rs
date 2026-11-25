//! CYG Game Server Guest SDK (`engine-sdk`) for building WIT Component rooms (`wasm32-wasip2`).

pub mod ctx;
pub mod envelope;
pub mod macros;
pub mod plugins;
pub mod room;

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../engine-wasm/wit/game.wit",
        world: "game-world",
        pub_export_macro: true,
        default_bindings_module: "engine_sdk::bindings",
    });
}

pub use bindings::{Guest, export};
pub use bindings::cyg::game::host::{
    self, RayHit, broadcast, finish_match, host_random_u32, host_send_delta, kick_player,
    nav_find_path, physics_raycast, physics_spawn_body, physics_step, physics3d_raycast,
    physics3d_spawn_body, physics3d_step, room_id, send_to, spatial_nearest_count,
    spatial_remove, spatial_upsert, spatial3d_nearest_count, spatial3d_remove, spatial3d_upsert,
};
pub use bytemuck::{Pod, Zeroable, bytes_of, from_bytes};
pub use ctx::{NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, RoomContext, Spatial2dCtx, Spatial3dCtx};
pub use envelope::{Envelope, decode_envelope, encode_message, encode_state};
pub use plugins::{LobbyListing, LobbyRoom, PluginSet, QueueRoom, QueuedPlayer, RelayRoom, RoomPlugin};
pub use postcard;
pub use room::GameRoom;
pub use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;
