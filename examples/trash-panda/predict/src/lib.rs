//! `trash_panda_predict.wasm`: the same `step_player` the server room runs, exported for the
//! browser's `room.predictWasm(entityId, bytes, { world })`.
//!
//! The 27 `Raccoon` fields are the predicted entity (`cyg_fields`), `Cmd` the input frame bytes
//! (`room.sendCommand`) and `World` the frozen snapshot of what the step reads that the static
//! town doesn't hold: the room clock and the cars the client saw.

use cyg_shared_engine::predict_step;
use trash_panda_sim::predict::{Cmd, Raccoon, World, predict_step_fn};

#[predict_step]
fn step(raccoon: &mut Raccoon, cmd: &Cmd, world: &World) {
    predict_step_fn(raccoon, cmd, world);
}
