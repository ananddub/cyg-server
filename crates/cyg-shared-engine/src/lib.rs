//! Shared deterministic game-engine core for both CYG servers (`engine-sdk`) and clients
//! (`cyg-client`, `cyg-web`, Unity/Godot/native).
//!
//! Write your shared `State`, `Input`, `Event`, and `SimStep` once in a crate depending on
//! `cyg-shared-engine`, then call the exact same simulation on:
//! - **Server WASM (`engine-sdk`):** authoritative room tick + state diffing
//! - **Client (`cyg-client` / `cyg-web`):** instant local prediction + ack-based rollback/replay

pub mod codec;
pub mod kinematics;
pub mod prediction;
pub mod timestep;
pub mod wasm_step;

pub use bytemuck;
pub use cyg_shared_engine_macros::{PredictInput, PredictState, PredictWorld};
/// Internal: the room macro lowers `#[predict]` to this. Not part of the user surface.
#[doc(hidden)]
pub use cyg_shared_engine_macros::predict_step;
pub use glam;
pub use postcard;
/// The shared wire codec (`Reader`, `WriteExt`, `Scalar`), also used by generated code.
pub use cyg_wire as wire;
pub use serde;
pub use serde_json;

pub use codec::{
    decode_tagged_command, encode_tagged_command, from_json_slice, from_postcard, to_json_vec,
    to_postcard,
};
pub use kinematics::{Body2D, Body3D, drift_2d, drift_3d, step_kinematic_2d, step_kinematic_3d};
pub use prediction::{
    DEFAULT_MAX_PENDING_INPUTS, InputBuffer, PendingInput, ReconcileOutcome, SimStep, reconcile,
};
pub use timestep::FixedTimestep;
pub use wasm_step::{PredictInput, PredictScalar, PredictState, PredictWorld, WorldValue};

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;

    #[derive(Debug, Clone, Copy, Default)]
    struct PlayerInput {
        wish: Vec2,
    }

    fn step_player(body: &mut Body2D, input: &PlayerInput, dt: f32) {
        *body = step_kinematic_2d(*body, input.wish, 10.0, dt, Some(Vec2::splat(50.0)));
    }

    #[test]
    fn fixed_timestep_accumulates_and_interpolates_alpha() {
        let mut ts = FixedTimestep::from_hz(20); // 0.05s per tick
        let mut ran = 0;
        let steps = ts.advance(0.125, |_dt, _tick| ran += 1);
        assert_eq!(steps, 2);
        assert_eq!(ran, 2);
        assert_eq!(ts.tick(), 2);
        assert!((ts.alpha() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn client_prediction_and_server_reconciliation_match_and_correct() {
        let dt = 0.05;
        let sim = step_player;
        let mut server = Body2D::default();
        let mut client = Body2D::default();
        let mut buffer = InputBuffer::default();

        // Client predicts 3 frames locally (seq 1..=3).
        for seq in 1..=3 {
            let input = PlayerInput {
                wish: Vec2::new(1.0, 0.0),
            };
            sim(&mut client, &input, dt);
            buffer.push(seq, dt, input);
        }

        // Server processes seq 1 and acks seq=1.
        sim(&mut server, &PlayerInput { wish: Vec2::new(1.0, 0.0) }, dt);
        let outcome = reconcile(&mut client, server, 1, &mut buffer, &sim, |a, b| {
            drift_2d(a.pos, b.pos) < 1e-5
        });
        assert_eq!(outcome, ReconcileOutcome::Matched { replayed_steps: 2 });
        assert_eq!(buffer.len(), 2);

        // Simulate server knockback/misprediction -> client snaps + replays remaining 2 inputs.
        server.pos.y = 5.0;
        let outcome = reconcile(&mut client, server, 1, &mut buffer, &sim, |a, b| {
            drift_2d(a.pos, b.pos) < 1e-5
        });
        assert_eq!(
            outcome,
            ReconcileOutcome::Corrected { replayed_steps: 2 }
        );
        assert!((client.pos.x - 1.5).abs() < 1e-5);
        assert!((client.pos.y - 5.0).abs() < 1e-5);
    }

    #[test]
    fn tagged_command_and_postcard_roundtrip() {
        #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        struct MoveCmd {
            dx: f32,
            dy: f32,
        }
        let payload = to_postcard(&MoveCmd { dx: 1.5, dy: -2.0 }).unwrap();
        let frame = encode_tagged_command(7, &payload);
        let (op, body) = decode_tagged_command(&frame).unwrap();
        assert_eq!(op, 7);
        assert_eq!(from_postcard::<MoveCmd>(body).unwrap(), MoveCmd { dx: 1.5, dy: -2.0 });
    }

    fn sample_wasm_step(vals: &mut [f32], cmd: &[u8], _entity_id: i32) {
        if let (Some(x), Some(dx_bytes)) = (vals.first_mut(), cmd.get(2..6)) {
            let dx = f32::from_le_bytes(dx_bytes.try_into().unwrap());
            *x += dx;
        }
    }

    crate::export_predict_step!(sample_wasm_step);

    #[test]
    fn export_predict_step_macro_runs_in_place() {
        let vptr = cyg_vals_buf(2);
        let cptr = cyg_cmd_buf(6);
        unsafe {
            std::slice::from_raw_parts_mut(vptr, 2).copy_from_slice(&[1.0, 2.0]);
            let mut cmd = [0u8; 6];
            cmd[2..6].copy_from_slice(&3.5f32.to_le_bytes());
            std::slice::from_raw_parts_mut(cptr, 6).copy_from_slice(&cmd);
        }
        cyg_predict_step(2, 6, 42);
        let out = unsafe { std::slice::from_raw_parts(vptr, 2) };
        assert!((out[0] - 4.5).abs() < 1e-6);
        assert!((out[1] - 2.0).abs() < 1e-6);
    }
}
