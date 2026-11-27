use crate::core::ClientState;
use crate::drift::DriftStatus;
use crate::interpolation::{Blend, FieldRule};
use crate::sim_reconciler::SimReconciler;

#[derive(Default)]
struct CompositeWorld {
    paddle_x: f32,
    puck_x: f32,
}

#[test]
fn sim_reconciler_rolls_back_composite_world_and_smooths_errors() {
    let mut sim = SimReconciler::new();
    let rule = FieldRule {
        blend: Blend::Linear,
        snap: 20.0,
    };
    assert!(sim.bind(1, "x", rule));
    assert!(sim.bind(2, "x", rule));

    // Initial authoritative state: paddle=0, puck=10
    sim.capture(&[0.0, 10.0]);
    let mut world = CompositeWorld::default();

    // Pending command moves paddle +2 and puck +1
    let cmd = [2u8];
    let ran = sim.reconcile_world(
        &mut world,
        |srv, w| {
            w.paddle_x = srv[0];
            w.puck_x = srv[1];
        },
        |w, c| {
            w.paddle_x += c[0] as f32;
            w.puck_x += (c[0] as f32) * 0.5;
        },
        |w, out| {
            out.push(w.paddle_x);
            out.push(w.puck_x);
        },
        std::iter::once((1, &cmd[..])),
    );
    assert!(ran);
    assert_eq!((world.paddle_x, world.puck_x), (2.0, 11.0));

    // Server disagrees slightly (paddle=0.5, puck=10.0) -> smoothed offset absorbs error
    sim.capture(&[0.5, 10.0]);
    sim.reconcile_world(
        &mut world,
        |srv, w| {
            w.paddle_x = srv[0];
            w.puck_x = srv[1];
        },
        |w, c| {
            w.paddle_x += c[0] as f32;
            w.puck_x += (c[0] as f32) * 0.5;
        },
        |w, out| {
            out.push(w.paddle_x);
            out.push(w.puck_x);
        },
        std::iter::once((1, &cmd[..])),
    );
    assert_eq!(sim.drift.classify(Some(0.3)), DriftStatus::Jitter);

    let mut view = Vec::new();
    assert!(sim.view(0.016, 10.0, &mut view));
    assert_eq!(view.len(), 2);
}

#[test]
fn ffi_sim_reconciler_c_abi_roundtrip() {
    use crate::ffi::{
        cyg_client_free, cyg_client_new, cyg_client_sim_advance, cyg_client_sim_bind,
        cyg_client_sim_clear, cyg_client_sim_correct, cyg_client_sim_server, cyg_client_sim_view,
    };
    use std::ptr;

    unsafe {
        assert_eq!(cyg_client_sim_bind(ptr::null_mut(), 1, ptr::null(), 0, 0.0, 0.0), 0);
        assert_eq!(cyg_client_sim_server(ptr::null(), ptr::null_mut(), 0, ptr::null_mut()), 0);

        let ptr = cyg_client_new();
        let field = b"x";
        assert_eq!(
            cyg_client_sim_bind(ptr, 10, field.as_ptr(), field.len() as i32, 0.0, 10.0),
            1
        );
        // Initially no server state yet
        let mut out = [0.0f32; 4];
        let mut rev = 0u32;
        assert_eq!(cyg_client_sim_server(ptr, out.as_mut_ptr(), 4, &mut rev), 0);

        // Feed direct capture via ClientState methods
        let mut cs = ClientState::new();
        cs.sim_bind(10, "x", FieldRule::default());
        cs.sim_correct(&[5.0]);
        cs.sim_advance(&[6.0]);
        assert!(!cs.sim_view(0.016, 12.0, &mut Vec::new()));

        cyg_client_sim_correct(ptr, [1.0].as_ptr(), 1);
        cyg_client_sim_advance(ptr, [2.0].as_ptr(), 1);
        assert_eq!(cyg_client_sim_view(ptr, 0.016, 12.0, out.as_mut_ptr(), 4), 0);

        cyg_client_sim_clear(ptr);
        cyg_client_free(ptr);
    }
}

#[test]
fn sim_reconciler_handles_angle_wraparound_and_snap_teleport() {
    let mut sim = SimReconciler::new();
    let ang_rule = FieldRule {
        blend: Blend::Angle { turn: 360.0 },
        snap: 90.0,
    };
    assert!(sim.bind(1, "yaw", ang_rule));
    sim.capture(&[350.0]);
    sim.advance(&[10.0]);
    // Server says 15.0 (only +5 deg from 10.0 across 0/360) -> smooths, does NOT snap
    sim.correct(&[15.0]);
    let mut view = Vec::new();
    assert!(sim.view(0.0, 12.0, &mut view));
    assert!((view[0] - 10.0).abs() < 1e-4);

    // Large teleport (> 90 deg) -> snaps immediately and resets drift
    sim.correct(&[200.0]);
    assert!(sim.view(0.016, 12.0, &mut view));
    assert!((view[0] - 200.0).abs() < 1e-4);
    assert_eq!(sim.drift.classify(None), DriftStatus::Matched);
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_sim_reconciler_never_panics_and_view_stays_finite(
            ops in prop::collection::vec((0u8..4, -500.0f32..500.0f32, -500.0f32..500.0f32), 1..50)
        ) {
            let mut sim = SimReconciler::new();
            sim.bind(1, "x", FieldRule { blend: Blend::Linear, snap: 100.0 });
            sim.bind(2, "y", FieldRule { blend: Blend::Linear, snap: 100.0 });
            let mut view = Vec::new();
            for (op, a, b) in ops {
                match op {
                    0 => sim.capture(&[a, b]),
                    1 => sim.advance(&[a, b]),
                    2 => sim.correct(&[a, b]),
                    _ => {
                        if sim.view(0.016, 12.0, &mut view) {
                            prop_assert!(view.iter().all(|v| v.is_finite()));
                        }
                    }
                }
            }
        }
    }
}
