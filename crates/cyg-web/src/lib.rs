//! `wasm-bindgen` browser & Node Web SDK wrapping `cyg-client`.

mod client;
mod lobby;
mod msg;
mod room;
mod state;

pub use client::Client;
pub use lobby::Lobby;
pub use room::Room;
pub use state::{EntityView, Prediction, RoomState};

#[inline]
pub(crate) fn now_ms() -> f64 {
    js_sys::Date::now()
}

#[inline]
pub(crate) fn now_u64() -> u64 {
    now_ms().max(0.0) as u64
}
