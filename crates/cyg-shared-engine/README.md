# cyg-shared-engine

Deterministic simulation code shared by the server (`engine-sdk`) and the browser / native clients: `FixedTimestep`, `SimStep`, `InputBuffer`, `reconcile`, `Body2D`/`Body3D`, and the prediction derives.

## Shared prediction step

Write the movement rule once; the server and the browser run the same function.

```rust
use cyg_shared_engine::{PredictInput, PredictState};

#[derive(Debug, Clone, PartialEq, Default, StateSync, PredictState)]
pub struct PlayerSt { pub x: f32, pub z: f32 }

#[derive(Debug, Clone, Copy, PartialEq, PredictInput, CygInput)]
pub enum Cmd { Move { dx: i8, dz: i8 } }

#[cyg::room(max_clients = 16)]
impl MainRoom {
    // Runs on the server and in the browser (game.predict.wasm). Must be pure.
    #[predict]
    fn step(player: &mut PlayerSt, cmd: &Cmd) { /* your movement rule */ }

    #[on_step]
    fn input(&mut self, client: Client, _number: u32, cmd: &Cmd) { /* server-only reactions */ }
}
```

`#[predict]` is read by `#[cyg::room]` (engine-sdk); it generates `cyg_predict_step`, `cyg_vals_buf` and `cyg_cmd_buf`, so you write no `extern`, export attribute or `export_predict_step!`. `cyg build` tree-shakes it into `game.predict.wasm`.

`#[predict_step]` and `export_predict_step!` stay as the lower-level pieces `#[predict]` expands to (and for a standalone `cdylib` without a room); a room does not call them.
