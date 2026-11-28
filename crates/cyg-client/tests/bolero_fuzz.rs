//! Bolero fuzzing & property harnesses for `cyg-client` untrusted packet, drift, and prediction stores.

use cyg_client::{ClientState, Drift, PredictedEventStore, SpawnStore};

#[test]
fn fuzz_client_state_feed_packet_arbitrary_bytes() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let mut client = ClientState::new();
        client.feed_packet(bytes);
    });
}

#[test]
fn fuzz_drift_and_prediction_stores_stay_safe() {
    bolero::check!()
        .with_type::<([f32; 3], [f32; 3], f32, Vec<(u8, u32)>)>()
        .for_each(|(pos, vel, err_dist, ops)| {
            let mut drift = Drift::new();
            drift.update(*err_dist);
            let _ = drift.classify(None);

            let mut spawns = SpawnStore::new();
            let mut events = PredictedEventStore::new();
            let mut rej_spawns = Vec::new();
            let mut rej_events = Vec::new();
            let mut now_ms = 100.0f64;

            for &(kind, id) in ops.iter().take(32) {
                now_ms += 16.0;
                match kind % 4 {
                    0 => {
                        let _ = spawns.spawn(1, id as u64, now_ms, None, *pos, *vel);
                    }
                    1 => {
                        let _ = spawns.confirm_fifo(Some(1), id as i32, Some(now_ms));
                    }
                    2 => {
                        let _ = events.predict(1, id as u64, Some(1), 0, now_ms, Some(50.0));
                    }
                    _ => {
                        events.tick(now_ms, &mut rej_events);
                        spawns.tick(now_ms, 0.016, &mut rej_spawns);
                    }
                }
            }
        });
}
