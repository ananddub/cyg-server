//! Predicting the player's own entity with the application's movement function.
//!
//! The server's values are captured whenever they are known to reflect every
//! command up to an acknowledged one. The prediction is those values with the
//! unacknowledged commands applied again; what that changes is hidden at first and
//! eased in. The application runs its function; everything else is here.

use smol_str::SmolStr;

use crate::drift::Drift;
use crate::interpolation::{Blend, FieldRule};

/// Most fields one prediction covers.
pub const MAX_PREDICTED_FIELDS: usize = 32;

pub struct Predictor {
    pub entity: i32,
    fields: Vec<(SmolStr, FieldRule)>,
    /// The server's values, and how often they were captured.
    server: Vec<f32>,
    revision: u32,
    /// The prediction: `server` with the pending commands applied.
    predicted: Vec<f32>,
    /// The prediction one command earlier, to draw between the two.
    previous: Vec<f32>,
    /// What is still being hidden of the latest corrections.
    offset: Vec<f32>,
    /// Rolling reconcile-drift telemetry.
    pub drift: Drift,
}

impl Predictor {
    /// Predict `fields` of `entity`. More than [`MAX_PREDICTED_FIELDS`] are cut.
    pub fn new(entity: i32, mut fields: Vec<(SmolStr, FieldRule)>) -> Self {
        fields.truncate(MAX_PREDICTED_FIELDS);
        Self {
            entity,
            fields,
            server: Vec::new(),
            revision: 0,
            predicted: Vec::new(),
            previous: Vec::new(),
            offset: Vec::new(),
            drift: Drift::new(),
        }
    }

    /// Predict one more field; the prediction starts over.
    pub fn add_field(&mut self, name: SmolStr, rule: FieldRule) {
        if self.fields.len() >= MAX_PREDICTED_FIELDS {
            return;
        }
        let mut fields = std::mem::take(&mut self.fields);
        fields.push((name, rule));
        *self = Self::new(self.entity, fields);
    }

    pub fn field_names(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|(name, _)| name.as_str())
    }

    /// Take in the server's values, one per field.
    pub fn capture(&mut self, values: &[f32]) {
        if values.len() != self.fields.len() {
            return;
        }
        if self.predicted.is_empty() {
            self.predicted = values.to_vec();
            self.previous = values.to_vec();
            self.offset = vec![0.0; values.len()];
        }
        self.server.clear();
        self.server.extend_from_slice(values);
        self.revision = self.revision.wrapping_add(1).max(1);
    }

    /// The server's values and their revision, which changes when they must be
    /// replayed onto. `None` until the entity has been seen.
    pub fn server(&self) -> Option<(&[f32], u32)> {
        (self.revision != 0).then_some((&self.server[..], self.revision))
    }

    pub fn predicted(&self) -> Option<&[f32]> {
        (!self.predicted.is_empty()).then_some(&self.predicted[..])
    }

    /// The prediction after a new command was applied to it.
    pub fn advance(&mut self, values: &[f32]) {
        if values.len() == self.predicted.len() {
            self.previous.clone_from(&self.predicted);
            self.predicted.clear();
            self.predicted.extend_from_slice(values);
        }
    }

    /// The prediction rebuilt from the server's values. The difference to the old
    /// one is kept aside, so that what is drawn does not jump, unless it is more
    /// than the field's `snap`.
    pub fn correct(&mut self, values: &[f32]) {
        if values.len() != self.predicted.len() {
            return;
        }
        let mut max_err = 0.0f32;
        let mut teleported = false;
        for (i, &value) in values.iter().enumerate() {
            let (_, rule) = self.fields[i];
            let error = difference(rule.blend, value, self.predicted[i]);
            let hidden = self.offset[i] + error;
            if rule.snap > 0.0 && hidden.abs() > rule.snap {
                // A teleport: nothing to hide or to come from.
                self.offset[i] = 0.0;
                self.previous[i] = value;
                teleported = true;
            } else {
                max_err = max_err.max(error.abs());
                self.offset[i] = hidden;
                // The step being drawn moves along with the correction.
                self.previous[i] -= error;
            }
        }
        if teleported {
            self.drift.reset();
        } else {
            self.drift.update(max_err);
        }
        self.predicted.clear();
        self.predicted.extend_from_slice(values);
    }

    /// What to draw after `dt` more seconds: the prediction, plus what is left of
    /// the corrections, which fade at `rate` per second (`0` shows them at once).
    pub fn view(&mut self, dt: f32, rate: f32, out: &mut Vec<f32>) {
        self.view_between(dt, rate, 1.0, out);
    }

    /// [`Self::view`] part of the way from the prediction one command ago to the
    /// current one: `part` is how much of a client tick has passed since the last
    /// command, from `0` to `1`. For drawing more often than commands are sent, at
    /// the price of showing moves up to a tick later.
    pub fn view_between(&mut self, dt: f32, rate: f32, part: f32, out: &mut Vec<f32>) {
        let keep = if rate > 0.0 {
            (-rate * dt.max(0.0)).exp()
        } else {
            0.0
        };
        let behind = if part.is_finite() {
            1.0 - part.clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.clear();
        for (i, offset) in self.offset.iter_mut().enumerate() {
            *offset *= keep;
            if offset.abs() < 1e-4 {
                *offset = 0.0;
            }
            let value = self.predicted[i];
            let lag = difference(self.fields[i].1.blend, value, self.previous[i]);
            out.push(value + lag * behind + *offset);
        }
    }
}

/// How far `from` is beyond `to`: `to + difference == from`, the short way round
/// for angles.
fn difference(blend: Blend, to: f32, from: f32) -> f32 {
    match blend {
        Blend::Angle { turn } if turn > 0.0 => {
            (from - to + turn / 2.0).rem_euclid(turn) - turn / 2.0
        }
        _ => from - to,
    }
}
