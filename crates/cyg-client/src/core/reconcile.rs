//! State in tick order, and acknowledgements matched to the state of their tick.
//!
//! State travels unreliably, so a frame may be late, lost or overtaken by a newer
//! one, while a command acknowledgement `(number, tick)` travels reliably and says
//! that the state of exactly `tick` includes the commands up to `number`. Two rules
//! keep the prediction from stepping back:
//!
//! * a field is never overwritten by a frame of an older tick than the one that set
//!   it (`Ticks::admit`);
//! * the prediction takes server values only from the state of the acknowledged
//!   tick itself, recorded as a sample when that frame arrives. The state of any
//!   other tick includes more or fewer commands than the acknowledged number.
//!   Until that frame is in, the commands stay in
//!   [`ClientState::pending_commands`] and are replayed onto the older values.
//! * a tick's state comes in several frames (public, private, reliable and unreliable
//!   ones, each stamped), the entity's fields spread over them, arriving in any order.
//!   Reading the entity as it stands when one frame lands would mix ticks, so every
//!   value received is remembered with its tick (`Ticks::history`) and the state *of a
//!   tick* is each field's newest value at or before it. A frame that completes a tick
//!   already taken (or an older one) corrects the samples after it and the values
//!   adopted from them (`Ticks::adopted`).
//! * what travels reliably (a flag flipping on landing) and what does not (the position)
//!   reaches the client on different paths, so a tick is only *sealed* once its unreliable
//!   frame is in (or two ticks after it are): the reliable half alone, the position still
//!   behind it, is not the state of that tick. Reliable frames are ordered before the
//!   acknowledgements, so they need no such wait.
//! * a tick whose state never comes is either lost or had nothing to say (a player
//!   standing still or against a wall changes nothing, so the server sends no
//!   frame). After a grace period the acknowledgement is answered by the newest
//!   state at or before its tick: unchanged is by far the likelier.

use std::collections::VecDeque;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use engine_webrtc_protocol::state::kind;

use super::predict::number;
use super::protocol::*;
use super::reader::Reader;
use super::ClientState;
use crate::predictor::MAX_PREDICTED_FIELDS;

/// Samples and acknowledgements kept while waiting for each other.
const MAX_WAITING: usize = 64;
/// Removed entities remembered, so that late frames do not bring them back.
const MAX_REMOVED: usize = 512;
/// Shortest wait for the state of an acknowledged tick, in milliseconds.
const MIN_GRACE_MS: f64 = 100.0;
/// Fields of the sim reconciler a sample holds.
const MAX_SIM_VALUES: usize = 32;
/// Values remembered per predicted field.
const MAX_HISTORY: usize = 64;

/// Whether tick `a` is before tick `b`, across the 32-bit wrap.
pub(crate) fn is_older(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

/// The values of the predicted fields in the state of one tick.
#[derive(Clone, PartialEq)]
struct Sample {
    tick: u32,
    predicted: Option<SmallVec<[f32; MAX_PREDICTED_FIELDS]>>,
    sim: Option<SmallVec<[f32; MAX_SIM_VALUES]>>,
}

#[derive(Default)]
pub(super) struct Ticks {
    /// The tick that last set each field.
    fields: FxHashMap<i32, FxHashMap<u8, u32>>,
    /// The tick each removed entity went at.
    removed: FxHashMap<i32, u32>,
    samples: VecDeque<Sample>,
    /// Acknowledgements whose tick's sample is not in yet, oldest first.
    /// `(number, tick, local ms it arrived)`.
    acks: VecDeque<(u32, u32, f64)>,
    /// Whether the frame being applied came reliably (`None`: unknown).
    pub(super) reliable: Option<bool>,
    /// Ticks of unreliable frames that carried the predicted entity, oldest first.
    unreliable: VecDeque<u32>,
    /// Each predicted field's values by the tick that set them, oldest first.
    history: FxHashMap<(i32, u8), VecDeque<(u32, f32)>>,
    /// The command number and sample last taken as the server's values: later frames of the
    /// same tick complete the sample and are taken again.
    adopted: Option<(u32, Sample)>,
    /// The tick of the frame being applied, if it is stamped.
    pub(super) frame: Option<u32>,
    /// The frame being applied changed an entity that is predicted.
    pub(super) touched: bool,
}

impl Ticks {
    pub(super) fn clear(&mut self) {
        self.fields.clear();
        self.removed.clear();
        self.clear_samples();
        self.frame = None;
        self.touched = false;
    }

    pub(super) fn clear_samples(&mut self) {
        self.samples.clear();
        self.acks.clear();
        self.adopted = None;
        self.history.clear();
        self.unreliable.clear();
    }

    pub(super) fn ack(&mut self, number: u32, tick: u32, now_ms: f64) {
        if self.acks.len() >= MAX_WAITING {
            self.acks.pop_front();
        }
        self.acks.push_back((number, tick, now_ms));
    }

    /// Whether the frame being applied may set `field` of `entity`: not if a newer
    /// tick did, or removed the entity. Unstamped frames carry no order.
    pub(super) fn admit(&mut self, entity: i32, field: u8) -> bool {
        let Some(tick) = self.frame else {
            return true;
        };
        if self.removed.get(&entity).is_some_and(|&gone| is_older(tick, gone)) {
            return false;
        }
        let fields = self.fields.entry(entity).or_default();
        match fields.get(&field) {
            Some(&set) if is_older(tick, set) => false,
            _ => {
                fields.insert(field, tick);
                true
            }
        }
    }

    pub(super) fn forget_entity(&mut self, entity: i32) {
        self.fields.remove(&entity);
        self.history.retain(|&(e, _), _| e != entity);
        let Some(tick) = self.frame else {
            self.removed.remove(&entity);
            return;
        };
        self.removed.insert(entity, tick);
        if self.removed.len() > MAX_REMOVED {
            self.removed.retain(|_, gone| !is_older(*gone, tick.wrapping_sub(MAX_REMOVED as u32)));
        }
    }

    pub(super) fn forget_field(&mut self, entity: i32, field: u8) {
        if let Some(fields) = self.fields.get_mut(&entity) {
            fields.remove(&field);
        }
        self.history.remove(&(entity, field));
    }

    /// An unreliable frame of `tick` carried the predicted entity.
    fn note_unreliable(&mut self, tick: u32) {
        if self.unreliable.contains(&tick) {
            return;
        }
        let at = self.unreliable.iter().rposition(|&t| !is_older(tick, t)).map_or(0, |i| i + 1);
        self.unreliable.insert(at, tick);
        if self.unreliable.len() > MAX_WAITING {
            self.unreliable.pop_front();
        }
    }

    /// Whether the state of `tick` is complete as far as can be told: the unreliable frame
    /// of it arrived, or a later one did (it was lost, or is overtaken for good).
    fn sealed(&self, tick: u32) -> bool {
        self.unreliable
            .iter()
            .any(|&t| t == tick || !is_older(t, tick.wrapping_add(2)))
    }

    /// Remember that `field` of `entity` was `value` in the state of `tick`.
    pub(super) fn note(&mut self, entity: i32, field: u8, tick: u32, value: f32) {
        let history = self.history.entry((entity, field)).or_default();
        let mut at = history.len();
        while at > 0 && is_older(tick, history[at - 1].0) {
            at -= 1;
        }
        if at > 0 && history[at - 1].0 == tick {
            history[at - 1].1 = value;
            return;
        }
        history.insert(at, (tick, value));
        if history.len() > MAX_HISTORY {
            history.pop_front();
        }
    }

    /// The newest value of `field` of `entity` at or before `tick`.
    fn value_at(&self, entity: i32, field: u8, tick: u32) -> Option<f32> {
        self.history
            .get(&(entity, field))?
            .iter()
            .rev()
            .find(|&&(set, _)| !is_older(tick, set))
            .map(|&(_, value)| value)
    }
}

impl ClientState {
    /// Whether acknowledgements are matched to the state of their tick: something
    /// is predicted, and the server stamps its state with ticks.
    pub(super) fn matches_ticks(&self) -> bool {
        self.state_time.is_some()
            && (self.predictor.is_some() || !self.sim_reconciler.bindings().is_empty())
    }

    /// The tick of a state frame, read ahead of applying it: the stamp closes it.
    pub(crate) fn frame_tick(buf: &[u8]) -> Option<u32> {
        let mut reader = Reader::new(buf);
        let mut stamp = None;
        while !reader.is_empty() {
            let code = reader.u8()?;
            let id = reader.i32()?;
            match code {
                OP_UPSERT => {
                    reader.u8()?;
                    skip_value(&mut reader)?;
                }
                OP_REMOVE | OP_ROOT | OP_COLLECTION_DROP | OP_MAP_NEW => {}
                OP_MAP_SET => {
                    skip_text(&mut reader)?;
                    skip_value(&mut reader)?;
                }
                OP_MAP_DELETE => skip_text(&mut reader)?,
                OP_ARRAY_SET => {
                    reader.u32()?;
                    skip_value(&mut reader)?;
                }
                OP_ARRAY_LEN => {
                    reader.u32()?;
                }
                OP_FIELD_CLEAR => {
                    reader.u8()?;
                }
                OP_TIME => {
                    reader.u32()?;
                    stamp = Some(id as u32);
                }
                _ => break,
            }
        }
        stamp
    }

    /// A stamped frame that carried the predicted entity was applied: the state of its
    /// tick is known (so far), and so is what it adds to the ticks after it.
    pub(super) fn record_sample(&mut self, tick: u32) {
        if self.ticks.reliable != Some(true) {
            self.ticks.note_unreliable(tick);
        }
        let at = self.ticks.samples.iter().rposition(|s| !is_older(tick, s.tick));
        match at {
            Some(i) if self.ticks.samples[i].tick == tick => {}
            _ => {
                if self.ticks.samples.len() >= MAX_WAITING {
                    self.ticks.samples.pop_front();
                }
                let blank = Sample { tick, predicted: None, sim: None };
                self.ticks.samples.insert(at.map_or(0, |i| i + 1), blank);
            }
        }
        // a late frame changes every tick after it that did not set the field itself
        for i in 0..self.ticks.samples.len() {
            let at = self.ticks.samples[i].tick;
            if is_older(at, tick) {
                continue;
            }
            let (predicted, sim) = (self.read_predicted_at(at), self.read_sim_at(at));
            self.ticks.samples[i].predicted = predicted;
            self.ticks.samples[i].sim = sim;
        }
        // values already taken from such a tick are taken again, completed
        if let Some((number, taken)) = self.ticks.adopted.take() {
            let mut sample = taken.clone();
            if !is_older(sample.tick, tick) {
                sample.predicted = self.read_predicted_at(sample.tick);
                sample.sim = self.read_sim_at(sample.tick);
            }
            if sample != taken {
                self.adopt(Some(&sample), number);
            }
            self.ticks.adopted = Some((number, sample));
        }
        self.reconcile_acks();
    }

    /// The predicted fields in the state of `tick`.
    fn read_predicted_at(&self, tick: u32) -> Option<SmallVec<[f32; MAX_PREDICTED_FIELDS]>> {
        let predictor = self.predictor.as_ref()?;
        predictor
            .field_names()
            .map(|name| self.value_in(predictor.entity, name, tick))
            .collect()
    }

    /// The sim reconciler's bound fields in the state of `tick`.
    fn read_sim_at(&self, tick: u32) -> Option<SmallVec<[f32; MAX_SIM_VALUES]>> {
        if self.sim_reconciler.bindings().is_empty() {
            return None;
        }
        self.sim_reconciler
            .bindings()
            .iter()
            .map(|b| self.value_in(b.entity_id, &b.field, tick))
            .collect()
    }

    /// `name` of `entity` in the state of `tick`: what was last received for it up to then,
    /// or, for a field never received with a stamp, what the state has now.
    fn value_in(&self, entity: i32, name: &str, tick: u32) -> Option<f32> {
        let id = self
            .entities
            .get(&entity)?
            .keys()
            .find(|id| self.fields.get(id).is_some_and(|m| m.name == name))?;
        self.ticks
            .value_at(entity, *id, tick)
            .or_else(|| self.get_field(entity, name).and_then(number))
    }

    /// Take the newest acknowledgement whose tick's sample is in as the server's
    /// values: they include exactly the commands up to its number.
    pub(super) fn reconcile_acks(&mut self) {
        let ticks = &self.ticks;
        let hit = ticks.acks.iter().enumerate().rev().find_map(|(i, &(number, tick, _))| {
            let at = ticks.samples.iter().rposition(|s| s.tick == tick && ticks.sealed(tick))?;
            Some((i, at, number))
        });
        let Some((ack, at, number)) = hit else {
            return;
        };
        self.ticks.acks.drain(..=ack);
        self.ticks.samples.drain(..at);
        let Some(sample) = self.ticks.samples.pop_front() else {
            return;
        };
        self.adopt(Some(&sample), number);
        self.ticks.adopted = Some((number, sample));
    }

    /// Answer acknowledgements whose tick's state did not come in time with the
    /// newest state at or before that tick (see the module docs). Run from
    /// [`ClientState::set_time`].
    pub(super) fn settle_acks(&mut self, now_ms: f64) {
        if self.ticks.acks.is_empty() {
            return;
        }
        let grace = self
            .clock
            .round_trip_ms()
            .map_or(MIN_GRACE_MS, |rtt| (rtt * 1.5).max(MIN_GRACE_MS));
        let Some(ack) = self.ticks.acks.iter().rposition(|&(_, _, at)| now_ms - at >= grace) else {
            return;
        };
        let (number, tick, _) = self.ticks.acks[ack];
        self.ticks.acks.drain(..=ack);
        let at = self.ticks.samples.iter().rposition(|s| !is_older(tick, s.tick));
        let sample = at.map(|at| {
            self.ticks.samples.drain(..at);
            self.ticks.samples.pop_front().expect("sample at `at`")
        });
        self.adopt(sample.as_ref(), number);
    }

    /// Take `sample` (or, without one, the state at hand) as the server's values,
    /// which include the commands up to `number`.
    fn adopt(&mut self, sample: Option<&Sample>, number: u32) {
        self.commands.trim_to(number);
        let Some(sample) = sample else {
            self.capture_server_values();
            return;
        };
        if let (Some(values), Some(predictor)) = (&sample.predicted, self.predictor.as_mut()) {
            predictor.capture(values);
        }
        if let Some(values) = &sample.sim {
            self.sim_reconciler.capture(values);
        }
    }
}

fn skip_text(reader: &mut Reader<'_>) -> Option<()> {
    let len = reader.u16()? as usize;
    reader.bytes(len)?;
    Some(())
}

fn skip_value(reader: &mut Reader<'_>) -> Option<()> {
    let size = match reader.u8()? {
        kind::I32 | kind::F32 | kind::REF => 4,
        kind::BOOL => 1,
        kind::I64 | kind::U64 | kind::F64 | kind::VEC2 => 8,
        kind::VEC3 => 12,
        kind::STR => return skip_text(reader),
        _ => return None,
    };
    reader.bytes(size)?;
    Some(())
}
