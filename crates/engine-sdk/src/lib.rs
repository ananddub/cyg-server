//! CYG Game Server Guest SDK (`engine-sdk`) for building Core WASM rooms (`wasm32-unknown-unknown`).

extern crate self as engine_sdk;

pub mod abi;
pub mod backend;
pub mod client;
pub mod clock;
pub mod collections;
pub mod ctx;
pub mod envelope;
pub mod input;
pub mod messages;
pub mod numbering;
pub mod plugins;
pub mod room;
pub mod schema_registry;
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
pub use backend::{BackendCodecError, CygBackend};
pub use client::{Client, JoinOptions};
pub use clock::{ClockCtx, RoomClock, TimerId};
pub use collections::{ArraySchema, MapKey, MapSchema, MapValue, Nested};
pub use engine_sdk_macros::{AutoSync, CygBackend, CygInput, CygMessage, CygOptions, StateSync, game_room, room};
pub use ctx::{
    BackendCtx, EmitError, InterestCtx, NavCtx, NetCtx, Physics2dCtx, Physics3dCtx, RoomContext,
    Spatial2dCtx, Spatial3dCtx, VoiceCtx,
};
pub use input::{ClientInputs, Input, InputBuffer, PushError, Reject, RewindRing};
pub use envelope::{Envelope, TAG_INPUT, TAG_MESSAGE, decode_envelope, encode_message, encode_state, encode_state_timed};
pub use messages::{CygInput, CygMessage, CygOptions, message_descriptor, write_dts, write_state_views_ts};
pub use plugins::{LobbyListing, LobbyRoom, PluginSet, QueueRoom, QueuedPlayer, RelayRoom, RoomPlugin};
pub use glam::{self, Quat, Vec2, Vec3};
pub use postcard;
/// The shared wire codec (`Reader`, `WriteExt`, `Scalar`), also used by generated code.
pub use cyg_wire as wire;
#[doc(hidden)]
pub use room::AutoSyncRoom;
pub use room::{AuthError, GameRoom};
pub use serde;
pub use serde::{Deserialize, Serialize};
pub use serde_json;
#[doc(hidden)]
pub use serde as __serde;
#[doc(hidden)]
pub use serde_json as __json;
pub use state::{
    MapTracker, OP_REMOVE, OP_UPSERT, Private, PrivateMap, SplitPatch, StateSync, StateTracker,
    IntoEntityId, StateView, SyncField, Syncable, schema_descriptor, ENTITY_SPAN, EntityKind, EntityBinder,
};

#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
#[cfg(all(not(target_arch = "wasm32"), test))]
mod view_entity_tests;
#[cfg(test)]
mod wire_migration_tests;

/// Sentinel the macro-generated glue feeds [`numbering::resolve`] for an input without a command number
/// (`on_input`); room code never sees it.
#[doc(hidden)]
pub const UNNUMBERED: u32 = u32::MAX;

/// The Rust examples in the READMEs, compiled (and run as doctests) against the current API: `cargo test --doc -p engine-sdk`.
/// A README example that no longer compiles fails here.
#[cfg(doctest)]
mod readme_examples {
    #[doc = include_str!("../../../README.md")]
    struct RootReadme;
    #[doc = include_str!("../../cyg/README.md")]
    struct CygReadme;
}
