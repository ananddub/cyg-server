//! Interpolated reading of the synced state (see the `interpolation` module).

use super::{ClientState, EntityValue};
use crate::interpolation::FieldRule;

impl ClientState {
    /// Smooth every numeric field called `name`; read it with
    /// [`Self::sample_f32`] at [`Self::render_time`].
    pub fn interpolate(&mut self, name: &str, rule: FieldRule) {
        self.smooth.add_rule(name, rule);
        // What is already known is the starting point.
        if let Some((_, time)) = self.state_time {
            for (&entity, fields) in &self.entities {
                for (&field, value) in fields {
                    let named = self.fields.get(&field).is_some_and(|m| m.name == name);
                    if let Some(value) = number(value).filter(|_| named) {
                        self.smooth.record(entity, field, rule, value);
                    }
                }
            }
            self.smooth.commit(time);
        }
        // The server learns the view delay from the next clock ping.
        self.clock.ping_soon();
    }

    /// How far behind to draw, and how long to carry on past the newest value.
    pub fn set_interpolation(&mut self, delay_ms: f64, max_extrapolation_ms: f64) {
        self.smooth.delay_ms = delay_ms.clamp(0.0, 1_000.0);
        self.smooth.max_extrapolation_ms = max_extrapolation_ms.clamp(0.0, 1_000.0);
        self.clock.ping_soon();
    }

    /// Follow curves between values instead of straight lines: smoother where
    /// motion bends, and never beyond the values on either side.
    pub fn set_curved_interpolation(&mut self, curved: bool) {
        self.smooth.curved = curved;
    }

    /// The server time to draw at local time `now_ms`: where the newest state
    /// should be by now, less the delay. Unknown until the clock is.
    pub fn render_time(&mut self, now_ms: f64) -> Option<f64> {
        let server_now = self.clock.server_time(now_ms)?;
        let one_way = self.clock.round_trip_ms()? / 2.0;
        Some(self.smooth.render_time(server_now, one_way))
    }

    /// A numeric field as it was at server time `time`. Fields that are not
    /// smoothed, or have no history, give their current value.
    pub fn sample_f32(&self, entity_id: i32, name: &str, time: f64) -> Option<f32> {
        let (&field, value) = self
            .entities
            .get(&entity_id)?
            .iter()
            .find(|(id, _)| self.fields.get(id).is_some_and(|m| m.name == name))?;
        let current = number(value)?;
        Some(
            self.smooth
                .sample(entity_id, field, time)
                .unwrap_or(current),
        )
    }

    /// Dead-reckon a numeric field forward up to `max_extrap_ms` when `time` is ahead
    /// of the newest server sample.
    pub fn reckon_f32(
        &self,
        entity_id: i32,
        name: &str,
        time: f64,
        max_extrap_ms: f64,
    ) -> Option<f32> {
        let (&field, value) = self
            .entities
            .get(&entity_id)?
            .iter()
            .find(|(id, _)| self.fields.get(id).is_some_and(|m| m.name == name))?;
        let current = number(value)?;
        Some(
            self.smooth
                .reckon(entity_id, field, time, max_extrap_ms)
                .unwrap_or(current),
        )
    }

    /// The view delay to report, if the application smooths anything.
    pub(super) fn view_delay_ms(&self) -> Option<u16> {
        self.smooth
            .is_active()
            .then(|| self.smooth.delay_ms.round() as u16)
    }

    /// Note a value that was just applied, if its field is smoothed.
    pub(super) fn record_smoothed(&mut self, entity: i32, field: u8, value: &EntityValue) {
        if !self.smooth.is_active() {
            return;
        }
        let rule = self
            .fields
            .get(&field)
            .and_then(|meta| self.smooth.rule(&meta.name));
        if let (Some(rule), Some(value)) = (rule, number(value)) {
            self.smooth.record(entity, field, rule, value);
        }
    }

    /// Give values whose payload carried no time the time they were likely made.
    pub(super) fn commit_unstamped(&mut self) {
        if !self.smooth.has_pending() {
            return;
        }
        let now = self.local_ms();
        match (self.clock.server_time(now), self.clock.round_trip_ms()) {
            (Some(server_now), Some(round_trip)) => {
                self.smooth.commit(server_now - round_trip / 2.0);
            }
            _ => self.smooth.discard_pending(),
        }
    }
}

fn number(value: &EntityValue) -> Option<f32> {
    match value {
        EntityValue::F32(v) => Some(*v),
        EntityValue::I32(v) => Some(*v as f32),
        _ => None,
    }
}
