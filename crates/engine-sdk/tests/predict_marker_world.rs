//! The 3-argument `#[predict]` (a frozen `&World`) with `events = path`, written the way a user
//! writes it: inside a `#[cyg::room]`, with no `extern`, `predict_step` or export macro. Ported
//! from the internal `cyg-shared-engine` world test; the exports must behave identically.

use cyg_shared_engine::wasm_step::WorldValue;
use cyg_shared_engine::{PredictInput, PredictState, PredictWorld};
use engine_sdk::{self as cyg, StateSync};

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct Car {
    id: u32,
    x: f32,
    vx: f32,
}

#[derive(Debug, Default, Clone, PartialEq, PredictWorld)]
struct World {
    server_time: f64,
    go_at: f64,
    #[predict_world(max = 4)]
    cars: Vec<Car>,
}

#[derive(Debug, Default, Clone, PartialEq, StateSync, PredictState)]
pub struct Hero {
    pub x: f32,
    pub score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, PredictInput)]
pub enum Cmd {
    Run { dt: f32 },
    Grab,
}

fn events() -> Vec<u8> {
    vec![7, 9]
}

#[derive(Default)]
pub struct R;

#[cyg::room(manual_sync)]
impl R {
    /// Runs only after `go_at`, boosted by the first car; `Grab` scores one point per car.
    #[predict(events = crate::events)]
    fn step(h: &mut Hero, cmd: &Cmd, world: &World) {
        match cmd {
            Cmd::Run { dt } if world.server_time >= world.go_at => {
                h.x += dt * world.cars.first().map_or(1.0, |c| c.vx);
            }
            Cmd::Grab => h.score += world.cars.len() as f32,
            _ => {}
        }
    }
}

#[test]
fn world_step_is_exported_and_matches_the_server_call() {
    let _: extern "C" fn(u32, u32, u32, i32) = cyg_predict_step_world;
    let _: extern "C" fn(u32, u32, i32) = cyg_predict_step;
    assert_eq!(cyg_world_schema_version(), World::schema_version());

    let w = World { server_time: 1000.0, go_at: 0.0, cars: vec![Car { id: 1, x: 0.0, vx: 2.0 }] };
    let wb = w.encode();
    let mut cmd = vec![0u8];
    cmd.extend_from_slice(&2.0f32.to_le_bytes());

    let mut server = Hero { x: 1.0, score: 0.0 };
    R::step(&mut server, &Cmd::Run { dt: 2.0 }, &w);

    // SAFETY: each export resizes its buffer before we write into it.
    unsafe {
        let vp = cyg_vals_buf(2);
        vp.write(1.0);
        vp.add(1).write(0.0);
        std::ptr::copy_nonoverlapping(cmd.as_ptr(), cyg_cmd_buf(cmd.len() as u32), cmd.len());
        std::ptr::copy_nonoverlapping(wb.as_ptr(), cyg_world_buf(wb.len() as u32), wb.len());
        cyg_predict_step_world(2, cmd.len() as u32, wb.len() as u32, 0);
        assert_eq!(vp.read(), server.x, "browser and server disagree");
        assert_eq!(vp.read(), 5.0);
        // The 2-argument entry has no world, so a strict `World` skips the step.
        cyg_predict_step(2, cmd.len() as u32, 0);
        assert_eq!(vp.read(), 5.0);
    }
}

#[test]
fn events_export_is_forwarded() {
    let n = cyg_predict_events_len() as usize;
    // SAFETY: the pointer/length pair names the newest events buffer.
    let got = unsafe { std::slice::from_raw_parts(cyg_predict_events_ptr(), n) };
    assert_eq!(got, &[7, 9]);
}
