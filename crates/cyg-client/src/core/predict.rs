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
        let Some((server, revision)) = self.prediction_server() else {
            return;
        };
        if revision == self.replayed {
            return;
        }
        let mut values = Values::from_slice(server);
        for (_, command) in self.pending_commands() {
            step(&mut values, command);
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
                _ => return,
            };
            values.push(value);
        }
        if let Some(predictor) = self.predictor.as_mut() {
            predictor.capture(&values);
        }
    }
}
