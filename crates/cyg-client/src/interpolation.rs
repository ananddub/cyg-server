//! Smoothing synced numbers: draw a little in the past, between two values the
//! server sent. Times are server milliseconds; there is no clock or I/O here.

use ringbuffer::{ConstGenericRingBuffer, RingBuffer};
use rustc_hash::FxHashMap;
use smol_str::SmolStr;

pub const DEFAULT_DELAY_MS: f64 = 100.0;
pub const DEFAULT_EXTRAPOLATION_MS: f64 = 100.0;
/// Values kept per field, about a second at 60 updates a second.
const MAX_SAMPLES: usize = 64;
/// Gaps between updates the usual spacing is taken from.
const GAPS: usize = 8;
/// Assumed spacing before any gap was seen.
const DEFAULT_SPACING_MS: f64 = 1_000.0 / 60.0;
/// A field's own gaps its spacing is taken from.
const OWN_GAPS: usize = 4;
/// A field silent for longer than this (or a few updates) was standing still.
const MIN_STANDSTILL_MS: f64 = 100.0;
/// The render time is held rather than turned back by less than this.
const HOLD_MS: f64 = 250.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Blend {
    #[default]
    Linear,
    /// Values wrap around after `turn` (360 for degrees); the short way is taken.
    /// A sampled value may lie just outside the range the server uses.
    Angle { turn: f32 },
}

/// How one field is smoothed.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FieldRule {
    pub blend: Blend,
    /// A change larger than this is a teleport and is not smoothed; `0` for none.
    pub snap: f32,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    time: f64,
    value: f32,
}

struct Track {
    rule: FieldRule,
    samples: ConstGenericRingBuffer<Sample, MAX_SAMPLES>,
    /// Latest gaps between this field's updates: a far object may get fewer.
    gaps: ConstGenericRingBuffer<f64, OWN_GAPS>,
}

impl Track {
    /// The change from `a` to `b`.
    fn delta(&self, a: f32, b: f32) -> f32 {
        match self.rule.blend {
            Blend::Angle { turn } if turn > 0.0 => {
                (b - a + turn / 2.0).rem_euclid(turn) - turn / 2.0
            }
            _ => b - a,
        }
    }

    fn teleports(&self, a: f32, b: f32) -> bool {
        self.rule.snap > 0.0 && self.delta(a, b).abs() > self.rule.snap
    }

    /// The usual time between this field's updates, if that is longer than
    /// between state updates in general.
    fn spacing(&self, general: f64) -> f64 {
        let own = self.gaps.iter().copied().reduce(f64::min);
        own.map_or(general, |own| own.max(general))
    }
}

pub struct Interpolator {
    rules: FxHashMap<SmolStr, FieldRule>,
    /// By entity and field id.
    tracks: FxHashMap<(i32, u8), Track>,
    /// Values of the payload being applied, whose time follows them.
    pending: Vec<(i32, u8, FieldRule, f32)>,
    /// How far behind the newest state to draw.
    pub delay_ms: f64,
    /// How far past the newest value to keep a late field moving; `0` to stop.
    pub max_extrapolation_ms: f64,
    /// Follow curves between values instead of straight lines.
    pub curved: bool,
    gaps: ConstGenericRingBuffer<f64, GAPS>,
    /// Time of the newest state seen.
    newest: Option<f64>,
    last_render: Option<f64>,
}

impl Default for Interpolator {
    fn default() -> Self {
        Self {
            rules: FxHashMap::default(),
            tracks: FxHashMap::default(),
            pending: Vec::new(),
            delay_ms: DEFAULT_DELAY_MS,
            max_extrapolation_ms: DEFAULT_EXTRAPOLATION_MS,
            curved: false,
            gaps: ConstGenericRingBuffer::new(),
            newest: None,
            last_render: None,
        }
    }
}

impl Interpolator {
    /// Smooth every field called `name`.
    pub fn add_rule(&mut self, name: &str, rule: FieldRule) {
        self.rules.insert(SmolStr::new(name), rule);
    }

    /// Whether any field is smoothed.
    pub fn is_active(&self) -> bool {
        !self.rules.is_empty()
    }

    pub fn rule(&self, name: &str) -> Option<FieldRule> {
        self.rules.get(name).copied()
    }

    /// Note a value whose time [`Self::commit`] will say.
    pub fn record(&mut self, entity: i32, field: u8, rule: FieldRule, value: f32) {
        if value.is_finite() {
            self.pending.push((entity, field, rule, value));
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn discard_pending(&mut self) {
        self.pending.clear();
    }

    /// The values noted since the last call are from server time `time`.
    pub fn commit(&mut self, time: f64) {
        let general = self.spacing();
        for (entity, field, rule, value) in self.pending.drain(..) {
            let track = self.tracks.entry((entity, field)).or_insert_with(|| Track {
                rule,
                samples: ConstGenericRingBuffer::new(),
                gaps: ConstGenericRingBuffer::new(),
            });
            track.rule = rule;
            let spacing = track.spacing(general);
            if let Some(&last) = track.samples.back() {
                // Packets may arrive out of order.
                if time < last.time {
                    continue;
                }
                if time == last.time {
                    if let Some(slot) = track.samples.back_mut() {
                        slot.value = value;
                    }
                    continue;
                }
                if value != last.value && time - last.time > standstill_after(spacing) {
                    // Unchanged values are not sent: it stayed put until just now.
                    track.samples.push(Sample {
                        time: time - spacing,
                        value: last.value,
                    });
                }
                track.gaps.push(time - last.time);
            }
            track.samples.push(Sample { time, value });
        }
        match self.newest {
            Some(newest) if time > newest => {
                self.gaps.push(time - newest);
                self.newest = Some(time);
            }
            Some(_) => {}
            None => self.newest = Some(time),
        }
    }

    /// The usual time between updates.
    fn spacing(&self) -> f64 {
        self.gaps
            .iter()
            .copied()
            .reduce(f64::min)
            .unwrap_or(DEFAULT_SPACING_MS)
    }

    /// The value of a field at server time `time`, if it has any samples.
    pub fn sample(&self, entity: i32, field: u8, time: f64) -> Option<f32> {
        let track = self.tracks.get(&(entity, field))?;
        let last = *track.samples.back()?;
        if time >= last.time {
            return Some(self.beyond(track, last, time));
        }
        let after = track
            .samples
            .iter()
            .position(|s| s.time > time)
            .unwrap_or(track.samples.len());
        let b = *track.samples.get(after)?;
        let Some(a) = after.checked_sub(1).and_then(|i| track.samples.get(i).copied()) else {
            return Some(b.value);
        };
        if track.teleports(a.value, b.value) {
            return Some(a.value);
        }
        let part = ((time - a.time) / (b.time - a.time)) as f32;
        if !self.curved || b.time - a.time > standstill_after(track.spacing(self.spacing())) {
            return Some(a.value + track.delta(a.value, b.value) * part);
        }
        let earlier = after.checked_sub(2).and_then(|i| track.samples.get(i).copied());
        let later = track.samples.get(after + 1).copied();
        Some(a.value + curve(track, earlier, a, b, later, part))
    }

    /// Past the newest sample: carry on for a moment if the update is late.
    fn beyond(&self, track: &Track, last: Sample, time: f64) -> f32 {
        let spacing = track.spacing(self.spacing());
        // Newer state without this field means that it stopped.
        let at_rest = self
            .newest
            .is_some_and(|newest| newest > last.time + 1.5 * spacing);
        let limit = self.max_extrapolation_ms;
        let Some(before) = track.samples.iter().rev().nth(1).copied() else {
            return last.value;
        };
        let step = last.time - before.time;
        if at_rest
            || limit <= 0.0
            || step > standstill_after(spacing)
            || track.teleports(before.value, last.value)
        {
            return last.value;
        }
        // Beyond the limit, return to what is known to be true.
        let late = time - last.time;
        let moving = if late <= limit {
            late
        } else {
            (2.0 * limit - late).max(0.0)
        };
        last.value + track.delta(before.value, last.value) * (moving / step) as f32
    }

    /// Dead-reckon a field forward from its newest two samples, capped at `max_extrap_ms`.
    /// Safe for `Blend::Angle` and skips extrapolation across `snap` teleports.
    pub fn reckon(&self, entity: i32, field: u8, time: f64, max_extrap_ms: f64) -> Option<f32> {
        let track = self.tracks.get(&(entity, field))?;
        let last = *track.samples.back()?;
        if time <= last.time {
            return self.sample(entity, field, time);
        }
        let Some(before) = track.samples.iter().rev().nth(1).copied() else {
            return Some(last.value);
        };
        let step = last.time - before.time;
        let limit = max_extrap_ms.max(0.0);
        if step <= 0.0 || limit <= 0.0 || track.teleports(before.value, last.value) {
            return Some(last.value);
        }
        let forward = (time - last.time).min(limit);
        Some(last.value + track.delta(before.value, last.value) * (forward / step) as f32)
    }

    /// The server time to draw, given the server's clock now and how long state
    /// takes to arrive.
    pub fn render_time(&mut self, server_now: f64, one_way_ms: f64) -> f64 {
        let target = server_now - one_way_ms - self.delay_ms;
        let time = match self.last_render {
            Some(last) if target < last && last - target < HOLD_MS => last,
            _ => target,
        };
        self.last_render = Some(time);
        time
    }

    pub fn remove_entity(&mut self, entity: i32) {
        self.tracks.retain(|&(id, _), _| id != entity);
    }

    pub fn remove_field(&mut self, entity: i32, field: u8) {
        self.tracks.remove(&(entity, field));
    }

    /// Forget all samples, keeping the rules, as for a new connection.
    pub fn clear(&mut self) {
        self.tracks.clear();
        self.pending.clear();
        self.gaps.clear();
        self.newest = None;
        self.last_render = None;
    }
}

/// The change from `a` after `part` of the way to `b`, along a cubic whose slopes
/// match the neighbouring values. Slopes are limited so that the value never
/// leaves the range from `a` to `b`: a curve must not overshoot a wall.
fn curve(
    track: &Track,
    earlier: Option<Sample>,
    a: Sample,
    b: Sample,
    later: Option<Sample>,
    part: f32,
) -> f32 {
    let span = (b.time - a.time) as f32;
    let step = track.delta(a.value, b.value);
    // The slope at an end, as the change it would make over the span: that of
    // the line across both neighbours, or of this segment where one is missing.
    // Level where the direction turns; at most three times the straight line.
    let slope = |across: Option<(f32, f64)>| {
        let slope = across.map_or(step, |(change, time)| change / time as f32 * span);
        if slope * step <= 0.0 {
            0.0
        } else {
            slope.abs().min(3.0 * step.abs()).copysign(step)
        }
    };
    let start = slope(
        earlier
            .filter(|e| !track.teleports(e.value, a.value))
            .map(|e| (track.delta(e.value, a.value) + step, b.time - e.time)),
    );
    let end = slope(
        later
            .filter(|l| !track.teleports(b.value, l.value))
            .map(|l| (step + track.delta(b.value, l.value), l.time - a.time)),
    );
    let (t2, t3) = (part * part, part * part * part);
    (t3 - 2.0 * t2 + part) * start + (3.0 * t2 - 2.0 * t3) * step + (t3 - t2) * end
}

fn standstill_after(spacing: f64) -> f64 {
    (2.5 * spacing).max(MIN_STANDSTILL_MS)
}
