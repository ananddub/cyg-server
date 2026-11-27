use crate::core::ClientState;
use crate::drift::{Drift, DriftStatus};
use crate::interpolation::{Blend, FieldRule, Interpolator};
use crate::prediction::InterpBuffer;

#[test]
fn drift_classifies_matched_jitter_and_diverging() {
    let mut d = Drift::new();
    assert_eq!(d.classify(None), DriftStatus::Matched);

    // Single spike -> peak rises above tolerance, ema stays low -> Jitter
    d.update(0.5);
    assert_eq!(d.classify(Some(0.2)), DriftStatus::Jitter);

    // Sustained corrections -> ema crosses tolerance -> Diverging
    for _ in 0..20 {
        d.update(0.5);
    }
    assert_eq!(d.classify(Some(0.2)), DriftStatus::Diverging);

    d.reset();
    assert_eq!(d.classify(None), DriftStatus::Matched);
}

#[test]
fn dead_reckoning_extrapolates_linear_and_angles_with_cap() {
    let mut interp = Interpolator::default();
    let rule = FieldRule {
        blend: Blend::Linear,
        snap: 0.0,
    };
    interp.record(1, 0, rule, 0.0);
    interp.commit(100.0);
    interp.record(1, 0, rule, 10.0);
    interp.commit(200.0);

    // Velocity = 10 units / 100ms = 0.1/ms. At 250ms (+50ms), value = 15.0
    let v = interp.reckon(1, 0, 250.0, 100.0).unwrap();
    assert!((v - 15.0).abs() < 1e-4);

    // Capped at max_extrap_ms = 100ms (so at 400ms, clamps to +100ms -> 20.0)
    let v_cap = interp.reckon(1, 0, 400.0, 100.0).unwrap();
    assert!((v_cap - 20.0).abs() < 1e-4);

    // Angle wraparound (350 -> 10 across 360 turn = +20 over 100ms -> +10 in 50ms -> 20.0)
    let ang_rule = FieldRule {
        blend: Blend::Angle { turn: 360.0 },
        snap: 0.0,
    };
    interp.record(2, 1, ang_rule, 350.0);
    interp.commit(100.0);
    interp.record(2, 1, ang_rule, 10.0);
    interp.commit(200.0);
    let ang = interp.reckon(2, 1, 250.0, 100.0).unwrap();
    assert!((ang - 20.0).abs() < 1e-4);
}

#[test]
fn interp_buffer_sample_reckoned_extrapolates_vec3() {
    let mut buf = InterpBuffer::default();
    buf.push_snapshot(1, 100, 0.0, 0.0, 0.0);
    buf.push_snapshot(1, 200, 10.0, 20.0, 0.0);

    let p = buf.sample_reckoned(1, 250.0, 100.0).unwrap();
    assert!((p[0] - 15.0).abs() < 1e-4);
    assert!((p[1] - 30.0).abs() < 1e-4);

    // Capped at 100ms
    let p_cap = buf.sample_reckoned(1, 500.0, 100.0).unwrap();
    assert!((p_cap[0] - 20.0).abs() < 1e-4);
}

#[test]
fn ffi_drift_and_reckon_c_abi_roundtrip() {
    use crate::ffi::{
        cyg_client_drift_metrics, cyg_client_drift_status, cyg_client_free, cyg_client_new,
        cyg_client_reckon_f32,
    };
    use std::ptr;

    unsafe {
        assert_eq!(cyg_client_drift_status(ptr::null(), 0.0), 0);
        assert_eq!(
            cyg_client_drift_metrics(ptr::null(), ptr::null_mut(), ptr::null_mut()),
            0
        );
        assert!(cyg_client_reckon_f32(ptr::null(), 1, ptr::null(), 0, 0.0, 100.0).is_nan());

        let ptr = cyg_client_new();
        assert_eq!(cyg_client_drift_status(ptr, 0.0), 0);
        let mut ema = -1.0f32;
        let mut peak = -1.0f32;
        assert_eq!(cyg_client_drift_metrics(ptr, &mut ema, &mut peak), 1);
        assert_eq!((ema, peak), (0.0, 0.0));

        // ClientState direct drift reset test
        let mut cs = ClientState::new();
        cs.prediction.reconcile(0, 1.0, 0.0, 0.0);
        assert_eq!(cs.drift_status(Some(0.2)), DriftStatus::Jitter);
        cs.reset_state();
        assert_eq!(cs.drift_status(None), DriftStatus::Matched);

        cyg_client_free(ptr);
    }
}

mod prop_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn proptest_drift_update_and_classify_stay_non_negative_and_safe(
            mags in prop::collection::vec(prop::num::f32::ANY, 1..40),
            tol in -1.0f32..5.0f32,
        ) {
            let mut d = Drift::new();
            for m in mags {
                d.update(m);
                prop_assert!(d.ema.is_finite() && d.ema >= 0.0);
                prop_assert!(d.peak.is_finite() && d.peak >= 0.0);
                let _ = d.classify(Some(tol));
            }
            d.reset();
            prop_assert_eq!(d.classify(None), DriftStatus::Matched);
        }

        #[test]
        fn proptest_reckon_stays_finite_and_bounded(
            v0 in -1000.0f32..1000.0f32,
            v1 in -1000.0f32..1000.0f32,
            dt in 1.0f64..200.0f64,
            query_extra in 0.0f64..500.0f64,
            max_extrap in 0.0f64..200.0f64,
        ) {
            let mut interp = Interpolator::default();
            let rule = FieldRule { blend: Blend::Linear, snap: 0.0 };
            interp.record(1, 0, rule, v0);
            interp.commit(100.0);
            interp.record(1, 0, rule, v1);
            interp.commit(100.0 + dt);
            let val = interp.reckon(1, 0, 100.0 + dt + query_extra, max_extrap).unwrap();
            prop_assert!(val.is_finite());

            let mut buf = InterpBuffer::default();
            buf.push_snapshot(1, 100, v0, 0.0, 0.0);
            buf.push_snapshot(1, 100 + dt as u32, v1, 0.0, 0.0);
            let pos = buf.sample_reckoned(1, (100.0 + dt + query_extra) as f32, max_extrap as f32).unwrap();
            prop_assert!(pos[0].is_finite() && pos[1].is_finite() && pos[2].is_finite());
        }
    }
}
