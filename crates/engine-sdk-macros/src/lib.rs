//! Procedural macros for `engine-sdk`: `#[derive(StateSync)]`, `#[derive(AutoSync)]`, and `#[game_room]`.

mod auto_sync;
mod cyg_backend;
mod cyg_input;
mod cyg_message;
mod cyg_options;
mod enum_codec;
mod game_room;
mod state_sync;

use proc_macro::TokenStream;

/// Derive `engine_sdk::StateSync` on a struct (`#[sync(unreliable)]` / `#[sync(view)]`).
#[proc_macro_derive(StateSync, attributes(sync))]
pub fn derive_state_sync(input: TokenStream) -> TokenStream {
    state_sync::expand(input.into()).into()
}

/// Derive `sync_all(&mut self, ctx)` and `snapshot_all(&self, ctx, client)` for `#[sync]` fields
/// (and optional `#[view]` `StateView` field).
#[proc_macro_derive(AutoSync, attributes(sync, view))]
pub fn derive_auto_sync(input: TokenStream) -> TokenStream {
    auto_sync::expand(input.into()).into()
}

/// Derive `engine_sdk::CygMessage` on an enum for server -> client typed events.
#[proc_macro_derive(CygMessage)]
pub fn derive_cyg_message(input: TokenStream) -> TokenStream {
    cyg_message::expand(input.into()).into()
}

/// Derive `engine_sdk::CygInput` on an enum for client -> server compact binary commands.
#[proc_macro_derive(CygInput)]
pub fn derive_cyg_input(input: TokenStream) -> TokenStream {
    cyg_input::expand(input.into()).into()
}

/// Derive `engine_sdk::CygOptions` on a join-options struct: its TypeScript interface for `cyg.gen.ts`.
#[proc_macro_derive(CygOptions)]
pub fn derive_cyg_options(input: TokenStream) -> TokenStream {
    cyg_options::expand(input.into()).into()
}

/// Derive `engine_sdk::CygBackend` on an enum for two-way backend WebSocket events.
#[proc_macro_derive(CygBackend, attributes(event))]
pub fn derive_cyg_backend(input: TokenStream) -> TokenStream {
    cyg_backend::expand(input.into()).into()
}

/// Attribute macro placed on `impl GameRoom for MyRoom` to export all Core WASM `extern "C"` hooks.
#[proc_macro_attribute]
pub fn game_room(attr: TokenStream, item: TokenStream) -> TokenStream {
    game_room::expand(attr.into(), item.into()).into()
}

/// Alias of [`game_room`]: `#[cyg::room]`-style unified `impl Room` with `#[on_create]`, `#[on_join]`,
/// `#[on_leave]`, `#[on_step]`, `#[on_message]`, `#[on_tick]`, `#[on_auth]` hook attributes.
#[proc_macro_attribute]
pub fn room(attr: TokenStream, item: TokenStream) -> TokenStream {
    game_room::expand(attr.into(), item.into()).into()
}
