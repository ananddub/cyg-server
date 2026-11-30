//! Predicting the player's own entity (see the `predictor` module). The
//! application's movement function is `step`: it changes the predicted values, in
//! the order the fields were named, by one command. It must depend on nothing but
//! those values and the command, as the server's does.

use smallvec::SmallVec;
use smol_str::SmolStr;

use super::{ClientState, EntityValue};
use crate::interpolation::FieldRule;
use crate::predictor::{MAX_PREDICTED_FIELDS, Predictor};

type Values = SmallVec<[f32; 8]>;

impl ClientState {
    /// Predict these numeric fields of `entity_id`, the player's own entity.
    pub fn predict(&mut self, entity_id: i32, fields: Vec<(SmolStr, FieldRule)>) {
        self.predictor = Some(Predictor::new(entity_id, fields));
        self.replayed = 0;
        self.capture_server_values();
    }

    /// Predict one more field of the entity given to [`Self::predict`].
    pub fn predict_field(&mut self, name: &str, rule: FieldRule) {
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.add_field(SmolStr::new(name), rule);
            self.replayed = 0;
            self.capture_server_values();
        }
    }

    pub fn stop_predicting(&mut self) {
        self.predictor = None;
    }

    /// The server's values to replay [`Self::pending_commands`] onto, and their
    /// revision. For hosts that run the movement function themselves; Rust
    /// callers use [`Self::predicted_command`] and [`Self::predicted_view`].
    pub fn prediction_server(&self) -> Option<(&[f32], u32)> {
        self.predictor.as_ref()?.server()
    }

    pub fn predicted(&self) -> Option<&[f32]> {
        self.predictor.as_ref()?.predicted()
    }

    /// The prediction after a new command was applied to it.
    pub fn set_predicted(&mut self, values: &[f32]) {
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.advance(values);
        }
    }

    /// The prediction rebuilt from [`Self::prediction_server`].
    pub fn correct_prediction(&mut self, values: &[f32]) {
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.correct(values);
        }
    }

    /// What to draw after `dt` more seconds, corrections fading at `rate` per
    /// second. `false` until there is a prediction.
    pub fn prediction_view(&mut self, dt: f32, rate: f32, out: &mut Vec<f32>) -> bool {
        let Some(predictor) = self.predictor.as_mut() else {
            return false;
        };
        predictor.view(dt, rate, out);
        !out.is_empty()
    }

    /// [`Self::prediction_view`] drawn `part` of a client tick after the last
    /// command (see [`Predictor::view_between`]).
    pub fn prediction_view_between(
        &mut self,
        dt: f32,
        rate: f32,
        part: f32,
        out: &mut Vec<f32>,
    ) -> bool {
        let Some(predictor) = self.predictor.as_mut() else {
            return false;
        };
        predictor.view_between(dt, rate, part, out);
        !out.is_empty()
    }

    /// Rebuild the prediction if newer server values have arrived.
    pub fn replay_prediction(&mut self, mut step: impl FnMut(&mut [f32], &[u8])) {
        self.replay_prediction_ctx(|values, command, _| step(values, command));
    }

    /// [`Self::replay_prediction`], also handing `step` the `ctx` each command was
    /// issued with (see [`Self::command_with_ctx`]).
    pub fn replay_prediction_ctx(&mut self, mut step: impl FnMut(&mut [f32], &[u8], &[u8])) {
        let Some((server, revision)) = self.prediction_server() else {
            return;
        };
        if revision == self.replayed {
            return;
        }
        let mut values = Values::from_slice(server);
        for (_, command, ctx) in self.pending_commands_ctx() {
            step(&mut values, command, ctx);
        }
        self.replayed = revision;
        self.correct_prediction(&values);
    }

    /// [`Self::command`], applied to the prediction at once.
    pub fn predicted_command(
        &mut self,
        data: &[u8],
        mut step: impl FnMut(&mut [f32], &[u8]),
    ) -> Option<SmallVec<[u8; 256]>> {
        // Onto the newest server values first, without the new command.
        self.replay_prediction(&mut step);
        let frame = self.command(data)?;
        if let Some(predicted) = self.predicted() {
            let mut values = Values::from_slice(predicted);
            step(&mut values, data);
            self.set_predicted(&values);
        }
        Some(frame)
    }

    /// [`Self::predicted_command`] with a `ctx` sidecar for the command.
    pub fn predicted_command_ctx(
        &mut self,
        data: &[u8],
        ctx: &[u8],
        mut step: impl FnMut(&mut [f32], &[u8], &[u8]),
    ) -> Option<SmallVec<[u8; 256]>> {
        self.replay_prediction_ctx(&mut step);
        let frame = self.command_with_ctx(data, ctx)?;
        if let Some(predicted) = self.predicted() {
            let mut values = Values::from_slice(predicted);
            step(&mut values, data, ctx);
            self.set_predicted(&values);
        }
        Some(frame)
    }

    /// [`Self::replay_prediction`], then [`Self::prediction_view`].
    pub fn predicted_view(
        &mut self,
        dt: f32,
        rate: f32,
        step: impl FnMut(&mut [f32], &[u8]),
        out: &mut Vec<f32>,
    ) -> bool {
        self.replay_prediction(step);
        self.prediction_view(dt, rate, out)
    }

    /// Take the state as the server's answer to the commands acknowledged so far.
    /// Right only just after an acknowledgement, or when none is pending.
    pub(super) fn capture_server_values(&mut self) {
        let Some(predictor) = self.predictor.as_ref() else {
            return;
        };
        let mut values: SmallVec<[f32; MAX_PREDICTED_FIELDS]> = SmallVec::new();
        for name in predictor.field_names() {
            let value = match self.get_field(predictor.entity, name) {
                Some(EntityValue::F32(v)) => *v,
                Some(EntityValue::I32(v)) => *v as f32,
                // flags and wide numbers predict as plain numbers too (`1.0` / `0.0` for a bool)
                Some(EntityValue::Bool(v)) => f32::from(u8::from(*v)),
                Some(EntityValue::F64(v)) => *v as f32,
                Some(EntityValue::I64(v)) => *v as f32,
                Some(EntityValue::U64(v)) => *v as f32,
                _ => return,
            };
            values.push(value);
        }
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.capture(&values);
        }
        self.capture_sim_values();
    }

    /// Spawn an optimistic local entity and return its stable `local_id`.
    pub fn spawn_predict(
        &mut self,
        kind: u16,
        token: u64,
        pos: [f32; 3],
        vel: [f32; 3],
    ) -> u32 {
        let now_ms = self.local_ms;
        let rtt_ms = self.clock.round_trip_ms();
        self.spawns.spawn(kind, token, now_ms, rtt_ms, pos, vel)
    }

    /// Correlate an incoming server entity with the oldest pending local spawn (FIFO).
    pub fn confirm_spawn_fifo(
        &mut self,
        kind: Option<u16>,
        server_entity_id: i32,
        server_born_ms: Option<f64>,
    ) -> Option<u32> {
        let local_id = self
            .spawns
            .confirm_fifo(kind, server_entity_id, server_born_ms)?;
        self.push_event(super::ClientEvent::SpawnConfirmed {
            local_id,
            server_entity_id,
        });
        Some(local_id)
    }

    /// Correlate an incoming server entity with a pending local spawn by `token`.
    pub fn confirm_spawn_token(
        &mut self,
        token: u64,
        server_entity_id: i32,
        server_born_ms: Option<f64>,
    ) -> Option<u32> {
        let local_id = self
            .spawns
            .confirm_by_token(token, server_entity_id, server_born_ms)?;
        self.push_event(super::ClientEvent::SpawnConfirmed {
            local_id,
            server_entity_id,
        });
        Some(local_id)
    }

    /// Advance unconfirmed spawns kinematically and emit `SpawnRejected` for expired ones.
    pub fn tick_spawns(&mut self, now_ms: f64, dt_sec: f32) {
        let mut rejected = Vec::new();
        self.spawns.tick(now_ms, dt_sec, &mut rejected);
        for local_id in rejected {
            self.push_event(super::ClientEvent::SpawnRejected { local_id });
        }
    }

    pub fn spawn_entry(&self, local_id: u32) -> Option<&crate::spawns::SpawnEntry> {
        self.spawns.get(local_id)
    }

    pub fn spawn_by_server(&self, server_entity_id: i32) -> Option<&crate::spawns::SpawnEntry> {
        self.spawns.get_by_server(server_entity_id)
    }

    pub fn spawn_count(&self) -> usize {
        self.spawns.len()
    }

    /// Predict an optimistic one-shot event on `channel_id` with `key`.
    /// When `sim_born` is true, attaches to the latest command seq and settles via
    /// `grace_ticks` (passing `0` uses `DEFAULT_GRACE_TICKS`). Otherwise uses wall-clock TTL.
    /// Returns `true` if newly inserted (replay-safe deduplication).
    pub fn predict_event(
        &mut self,
        channel_id: u32,
        key: u64,
        sim_born: bool,
        grace_ticks: u32,
    ) -> bool {
        let birth_seq = sim_born.then(|| self.last_command());
        let grace = if grace_ticks == 0 {
            crate::predicted_events::DEFAULT_GRACE_TICKS
        } else {
            grace_ticks
        };
        let now_ms = self.local_ms;
        let rtt_ms = self.clock.round_trip_ms();
        self.predicted_events
            .predict(channel_id, key, birth_seq, grace, now_ms, rtt_ms)
    }

    /// Confirm a pending predicted event by `(channel_id, key)`.
    pub fn confirm_predicted_event(&mut self, channel_id: u32, key: u64) -> bool {
        if self.predicted_events.confirm(channel_id, key) {
            self.push_event(super::ClientEvent::PredictedEventConfirmed { channel_id, key });
            return true;
        }
        false
    }

    /// Confirm the oldest pending predicted event in `channel_id`.
    pub fn confirm_predicted_channel(&mut self, channel_id: u32) -> Option<u64> {
        let key = self.predicted_events.confirm_oldest(channel_id)?;
        self.push_event(super::ClientEvent::PredictedEventConfirmed { channel_id, key });
        Some(key)
    }

    /// Explicitly reject a pending predicted event and emit `PredictedEventRejected`.
    pub fn reject_predicted_event(&mut self, channel_id: u32, key: u64) -> bool {
        if self.predicted_events.reject(channel_id, key) {
            self.push_event(super::ClientEvent::PredictedEventRejected { channel_id, key });
            return true;
        }
        false
    }

    /// Expire UI-born predicted events whose wall-clock TTL has elapsed.
    pub fn tick_predicted_events(&mut self, now_ms: f64) {
        let mut rejected = Vec::new();
        self.predicted_events.tick(now_ms, &mut rejected);
        for (channel_id, key) in rejected {
            self.push_event(super::ClientEvent::PredictedEventRejected { channel_id, key });
        }
    }

    pub fn has_predicted_event(&self, channel_id: u32, key: u64) -> bool {
        self.predicted_events.has(channel_id, key)
    }

    pub fn has_predicted_channel(&self, channel_id: u32) -> bool {
        self.predicted_events.has_channel(channel_id)
    }

    /// Current rolling reconcile-drift telemetry `(ema, peak)` from the active
    /// `Predictor` (or `PredictionState` fallback).
    pub fn drift(&self) -> crate::drift::Drift {
        self.predictor
            .as_ref()
            .map_or(self.prediction.drift, |p| p.drift)
    }

    /// Classify current prediction drift (`Matched`, `Jitter`, or `Diverging`).
    pub fn drift_status(&self, tolerance: Option<f32>) -> crate::drift::DriftStatus {
        self.drift().classify(tolerance)
    }

    /// Bind `(entity_id, field)` to the composite `SimReconciler`.
    pub fn sim_bind(&mut self, entity_id: i32, field: &str, rule: FieldRule) -> bool {
        let ok = self.sim_reconciler.bind(entity_id, field, rule);
        self.sim_replayed = 0;
        self.capture_sim_values();
        ok
    }

    pub fn sim_clear(&mut self) {
        self.sim_reconciler.clear_bindings();
        self.sim_replayed = 0;
    }

    pub fn sim_server(&self) -> Option<(&[f32], u32)> {
        self.sim_reconciler.server()
    }

    pub fn sim_correct(&mut self, pose: &[f32]) {
        self.sim_reconciler.correct(pose);
    }

    pub fn sim_advance(&mut self, pose: &[f32]) {
        self.sim_reconciler.advance(pose);
    }

    pub fn sim_view(&mut self, dt: f32, rate: f32, out: &mut Vec<f32>) -> bool {
        self.sim_reconciler.view(dt, rate, out)
    }

    /// Roll back and replay an opaque world `W` if newer server values arrived.
    pub fn sim_reconcile_world<W>(
        &mut self,
        world: &mut W,
        adopt: impl FnMut(&[f32], &mut W),
        step: impl FnMut(&mut W, &[u8]),
        pose: impl FnMut(&W, &mut Vec<f32>),
    ) -> bool {
        let Some((_, revision)) = self.sim_reconciler.server() else {
            return false;
        };
        if revision == self.sim_replayed {
            return false;
        }
        let pending = self
            .commands
            .pending
            .iter()
            .map(|(n, d)| (*n, &d[..]));
        let ran = self
            .sim_reconciler
            .reconcile_world(world, adopt, step, pose, pending);
        if ran {
            self.sim_replayed = revision;
        }
        ran
    }

    pub(super) fn capture_sim_values(&mut self) {
        if self.sim_reconciler.bindings().is_empty() {
            return;
        }
        let mut values: SmallVec<[f32; 32]> = SmallVec::new();
        for b in self.sim_reconciler.bindings() {
            let value = match self.get_field(b.entity_id, &b.field) {
                Some(EntityValue::F32(v)) => *v,
                Some(EntityValue::I32(v)) => *v as f32,
                // flags and wide numbers predict as plain numbers too (`1.0` / `0.0` for a bool)
                Some(EntityValue::Bool(v)) => f32::from(u8::from(*v)),
                Some(EntityValue::F64(v)) => *v as f32,
                Some(EntityValue::I64(v)) => *v as f32,
                Some(EntityValue::U64(v)) => *v as f32,
                _ => return,
            };
            values.push(value);
        }
        self.sim_reconciler.capture(&values);
    }
}
