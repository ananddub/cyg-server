//! Composite / multi-entity & opaque physics-world rollback (`SimReconciler`).
//!
//! Unlike `Predictor` (which tracks one entity's flat fields), `SimReconciler`
//! binds multiple `(entity_id, field)` pairs and/or an opaque simulation world
//! `W`, re-adopting authoritative server scalars on ack, replaying all pending
//! commands, smoothing visual pose offsets, and feeding rolling `Drift` telemetry.

use smol_str::SmolStr;

use crate::drift::Drift;
use crate::interpolation::{Blend, FieldRule};

/// Maximum scalar pose fields tracked across all bound entities in one `SimReconciler`.
pub const MAX_SIM_FIELDS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct SimBinding {
    pub entity_id: i32,
    pub field: SmolStr,
    pub rule: FieldRule,
}

#[derive(Debug, Default)]
pub struct SimReconciler {
    bindings: Vec<SimBinding>,
    server: Vec<f32>,
    revision: u32,
    predicted: Vec<f32>,
    offset: Vec<f32>,
    scratch: Vec<f32>,
    pub drift: Drift,
}

impl SimReconciler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `(entity_id, field)` to the composite pose vector.
    pub fn bind(&mut self, entity_id: i32, field: impl Into<SmolStr>, rule: FieldRule) -> bool {
        if self.bindings.len() >= MAX_SIM_FIELDS {
            return false;
        }
        self.bindings.push(SimBinding {
            entity_id,
            field: field.into(),
            rule,
        });
        self.server.clear();
        self.predicted.clear();
        self.offset.clear();
        self.revision = 0;
        self.drift.reset();
        true
    }

    pub fn clear_bindings(&mut self) {
        self.bindings.clear();
        self.server.clear();
        self.predicted.clear();
        self.offset.clear();
        self.revision = 0;
        self.drift.reset();
    }

    pub fn bindings(&self) -> &[SimBinding] {
        &self.bindings
    }

    /// Capture authoritative server values for all bound fields.
    pub fn capture(&mut self, values: &[f32]) {
        if values.len() != self.bindings.len() || values.is_empty() {
            return;
        }
        if self.predicted.is_empty() {
            self.predicted = values.to_vec();
            self.offset = vec![0.0; values.len()];
        }
        self.server.clear();
        self.server.extend_from_slice(values);
        self.revision = self.revision.wrapping_add(1).max(1);
    }

    pub fn server(&self) -> Option<(&[f32], u32)> {
        (self.revision != 0).then_some((&self.server[..], self.revision))
    }

    pub fn predicted(&self) -> Option<&[f32]> {
        (!self.predicted.is_empty()).then_some(&self.predicted[..])
    }

    pub fn advance(&mut self, pose: &[f32]) {
        if pose.len() == self.predicted.len() {
            self.predicted.clear();
            self.predicted.extend_from_slice(pose);
        }
    }

    /// Apply a newly replayed authoritative pose, absorbing non-teleport errors
    /// into the smooth visual offset and updating `Drift`.
    pub fn correct(&mut self, pose: &[f32]) {
        if pose.len() != self.predicted.len() {
            return;
        }
        let mut max_err = 0.0f32;
        let mut teleported = false;
        for (i, &val) in pose.iter().enumerate() {
            let rule = self
                .bindings
                .get(i)
                .map_or(FieldRule::default(), |b| b.rule);
            let error = diff(rule.blend, val, self.predicted[i]);
            let hidden = self.offset[i] + error;
            if rule.snap > 0.0 && hidden.abs() > rule.snap {
                self.offset[i] = 0.0;
                teleported = true;
            } else {
                max_err = max_err.max(error.abs());
                self.offset[i] = hidden;
            }
        }
        if teleported {
            self.drift.reset();
        } else {
            self.drift.update(max_err);
        }
        self.predicted.clear();
        self.predicted.extend_from_slice(pose);
    }

    /// Full opaque-world rollback: adopt server scalars into `world`, replay every
    /// pending command through `step`, extract the new `pose`, and smooth errors.
    pub fn reconcile_world<'a, W>(
        &mut self,
        world: &mut W,
        mut adopt: impl FnMut(&[f32], &mut W),
        mut step: impl FnMut(&mut W, &[u8]),
        mut pose: impl FnMut(&W, &mut Vec<f32>),
        pending_commands: impl Iterator<Item = (u32, &'a [u8])>,
    ) -> bool {
        let Some(server) = (!self.server.is_empty()).then_some(&self.server[..]) else {
            return false;
        };
        adopt(server, world);
        for (_, cmd) in pending_commands {
            step(world, cmd);
        }
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        pose(world, &mut out);
        if self.predicted.is_empty() {
            self.predicted.extend_from_slice(&out);
            self.offset.resize(out.len(), 0.0);
        } else {
            self.correct(&out);
        }
        self.scratch = out;
        true
    }

    /// Render pose after `dt` seconds, decaying visual offsets at `rate`/sec.
    pub fn view(&mut self, dt: f32, rate: f32, out: &mut Vec<f32>) -> bool {
        if self.predicted.is_empty() {
            return false;
        }
        let keep = if rate > 0.0 {
            (-rate * dt.max(0.0)).exp()
        } else {
            0.0
        };
        out.clear();
        for (i, offset) in self.offset.iter_mut().enumerate() {
            *offset *= keep;
            if offset.abs() < 1e-4 {
                *offset = 0.0;
            }
            out.push(self.predicted[i] + *offset);
        }
        true
    }
}

#[inline]
fn diff(blend: Blend, to: f32, from: f32) -> f32 {
    match blend {
        Blend::Angle { turn } if turn > 0.0 => {
            (from - to + turn / 2.0).rem_euclid(turn) - turn / 2.0
        }
        _ => from - to,
    }
}
