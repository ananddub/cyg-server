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

use cyg_shared_engine::predict_step;
use sim::predict::{Cmd, World, predict_step_fn};
use sim::step::PlayerMotion;

/// The browser's prediction export (`cyg_predict_step*`): the very `step_player` the room runs per
/// input frame. It reaches no host import, which `cyg build` verifies. `events` exports
/// `cyg_predict_events_*`: what the newest step set off (`sim::predict::events_bytes`), a lamp post
/// knocked over or a townsperson run over, which the browser reads right after stepping a frame by hand.
#[predict_step(events = sim::predict::events_bytes)]
fn step(player: &mut PlayerMotion, cmd: &Cmd, world: &World) {
    predict_step_fn(player, cmd, world);
}
