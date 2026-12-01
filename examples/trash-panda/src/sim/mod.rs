//! Trash Panda Royale: the pure, deterministic shared simulation (no Colyseus, no I/O).
//!
//! Ported from the TypeScript `src/shared/*` of the original game:
//! constants, `mulberry32`, plane geometry, the baked town + collision queries (`town`), traffic
//! lanes, districts, sewer, trains, the fumes zone, hitscan, outfits and the player step
//! (`sim::step_player`: foot, driving, car/train roof, climb, bins, sewer, gulls, weapons, grenades).
//!
//! `predict` wires the step into the cyg prediction ABI (`PredictState` / `PredictInput` /
//! `PredictWorld`) so the same code runs on the server room and in the browser.

pub mod consts;
pub mod geom;
pub mod hitscan;
pub mod lanes;
pub mod layout;
pub mod outfit;
pub mod predict;
pub mod rng;
pub mod sewer;
pub mod step;
pub mod town;
pub mod train;
pub mod zone;

pub use step::{step_player, InputLike, PlayerMotion, SimCtx, WorldView};
pub use town::Town;
