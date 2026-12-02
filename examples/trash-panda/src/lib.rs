//! Trash Panda Royale as one game crate. `cyg build` compiles it to a single `game.wasm`
//! (`cdylib`) and tree-shakes the `cyg_predict_*` half into `game.predict.wasm` for the browser.
//!
//! * [`sim`]: the pure deterministic simulation shared by server and browser (constants, geometry,
//!   the baked town, trains, hitscan, the player step) and its prediction ABI (`sim::predict`).
//! * [`state`]: what is synced to clients (`state`) and the server-side runtime model (`state::model`).
//! * [`room`]: the `town` room (`#[room]` hooks) and its systems.

pub mod room;
pub mod sim;
pub mod state;

pub use room::TownRoom;
