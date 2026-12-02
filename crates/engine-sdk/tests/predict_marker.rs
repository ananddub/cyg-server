//! `#[predict]` inside a `#[room]` impl: one method is both the server's step and the browser's
//! `cyg_predict_step` export, with no `extern`, `predict_step` or `export_predict_step!` in user code.

use cyg_shared_engine::{PredictInput, PredictState};
use engine_sdk::{self as cyg, Client, CygInput, StateSync};

#[derive(Debug, Clone, PartialEq, Default, StateSync, PredictState)]
pub struct Pos {
    pub x: f32,
    pub z: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, PredictInput, CygInput)]
pub enum Cmd {
    Move { dx: i8, dz: i8 },
}

#[derive(Default)]
pub struct R {
    players: Vec<Pos>,
}

#[cyg::room(manual_sync)]
impl R {
    #[predict]
    fn step(p: &mut Pos, cmd: &Cmd) {
        let Cmd::Move { dx, dz } = *cmd;
        p.x += f32::from(dx) * 0.5;
        p.z += f32::from(dz) * 0.25;
    }

    #[on_step]
    fn input(&mut self, _client: Client, _number: u32, cmd: &Cmd) {
        if let Some(p) = self.players.first_mut() {
            Self::step(p, cmd);
        }
    }
}

#[test]
fn browser_export_runs_the_same_fn_as_the_server() {
    // Server side: the room method itself.
    let mut server = Pos { x: 1.0, z: 2.0 };
    R::step(&mut server, &Cmd::Move { dx: 4, dz: -8 });

    // Browser side: raw buffers through the generated exports, same inputs.
    let vals = cyg_vals_buf(2);
    let cmd = cyg_cmd_buf(3);
    unsafe {
        std::slice::from_raw_parts_mut(vals, 2).copy_from_slice(&[1.0, 2.0]);
        std::slice::from_raw_parts_mut(cmd, 3).copy_from_slice(&[0, 4u8, (-8i8) as u8]);
    }
    cyg_predict_step(2, 3, 0);
    let out = unsafe { std::slice::from_raw_parts(vals, 2) };
    assert_eq!(out, &[server.x, server.z], "browser and server disagree");
    assert_eq!(out, &[3.0, 0.0]);
}
