//! Client-side prediction, server reconciliation, smooth error decay, and remote entity interpolation.

use std::collections::VecDeque;

use rustc_hash::FxHashMap;

const MAX_PENDING_INPUTS: usize = 256;
const MAX_ENTITY_SNAPSHOTS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PredictedInput {
    pub seq: u32,
    pub dx: f32,
    pub dy: f32,
    pub dz: f32,
    pub dt: f32,
}

pub struct PredictionState {
    pub pos: [f32; 3],
    pub visual: [f32; 3],
    pub error_offset: [f32; 3],
    pub speed: f32,
    pub snap_threshold: f32,
    pub pending: VecDeque<PredictedInput>,
}

impl Default for PredictionState {
    fn default() -> Self {
        Self::new()
    }
}

impl PredictionState {
    pub fn new() -> Self {
        Self {
            pos: [0.0; 3],
            visual: [0.0; 3],
            error_offset: [0.0; 3],
            speed: 1.0,
            snap_threshold: 50.0,
            pending: VecDeque::with_capacity(64),
        }
    }

    #[inline]
    fn step_pos(pos: &mut [f32; 3], speed: f32, inp: &PredictedInput) {
        pos[0] += inp.dx * speed * inp.dt;
        pos[1] += inp.dy * speed * inp.dt;
        pos[2] += inp.dz * speed * inp.dt;
    }

    /// Record an input, predict the next local position, and return the sequence number.
    pub fn push_and_predict(&mut self, seq: u32, dx: f32, dy: f32, dz: f32, dt: f32) {
        let inp = PredictedInput {
            seq,
            dx,
            dy,
            dz,
            dt,
        };
        if self.pending.len() >= MAX_PENDING_INPUTS {
            self.pending.pop_front();
        }
        Self::step_pos(&mut self.pos, self.speed, &inp);
        self.pending.push_back(inp);
        self.refresh_visual();
    }

    /// Reconcile against an authoritative server state at `ack_seq`, replaying unacknowledged inputs.
    pub fn reconcile(&mut self, ack_seq: u32, server_x: f32, server_y: f32, server_z: f32) {
        while let Some(front) = self.pending.front() {
            if front.seq <= ack_seq {
                self.pending.pop_front();
            } else {
                break;
            }
        }

        let old_pos = self.pos;
        self.pos = [server_x, server_y, server_z];
        for inp in &self.pending {
            Self::step_pos(&mut self.pos, self.speed, inp);
        }

        let ex = old_pos[0] - self.pos[0];
        let ey = old_pos[1] - self.pos[1];
        let ez = old_pos[2] - self.pos[2];
        let err_sq = ex * ex + ey * ey + ez * ez;
        if err_sq > self.snap_threshold * self.snap_threshold {
            self.error_offset = [0.0; 3];
        } else {
            self.error_offset[0] += ex;
            self.error_offset[1] += ey;
            self.error_offset[2] += ez;
        }
        self.refresh_visual();
    }

    /// Decay visual correction offset smoothly over `dt` seconds.
    pub fn smooth_visual(&mut self, dt: f32, decay_rate: f32) {
        let factor = (-decay_rate.max(0.0) * dt.max(0.0)).exp();
        self.error_offset[0] *= factor;
        self.error_offset[1] *= factor;
        self.error_offset[2] *= factor;
        if self.error_offset[0].abs() < 1e-4 {
            self.error_offset[0] = 0.0;
        }
        if self.error_offset[1].abs() < 1e-4 {
            self.error_offset[1] = 0.0;
        }
        if self.error_offset[2].abs() < 1e-4 {
            self.error_offset[2] = 0.0;
        }
        self.refresh_visual();
    }

    #[inline]
    fn refresh_visual(&mut self) {
        self.visual[0] = self.pos[0] + self.error_offset[0];
        self.visual[1] = self.pos[1] + self.error_offset[1];
        self.visual[2] = self.pos[2] + self.error_offset[2];
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntitySnapshot {
    pub server_ms: u32,
    pub pos: [f32; 3],
}

#[derive(Default)]
pub struct InterpBuffer {
    tracks: FxHashMap<i32, VecDeque<EntitySnapshot>>,
}

impl InterpBuffer {
    pub fn push_snapshot(&mut self, entity_id: i32, server_ms: u32, x: f32, y: f32, z: f32) {
        let q = self
            .tracks
            .entry(entity_id)
            .or_insert_with(|| VecDeque::with_capacity(16));
        if let Some(last) = q.back_mut()
            && server_ms == last.server_ms
        {
            last.pos = [x, y, z];
            return;
        }
        if q.len() >= MAX_ENTITY_SNAPSHOTS {
            q.pop_front();
        }
        q.push_back(EntitySnapshot {
            server_ms,
            pos: [x, y, z],
        });
    }

    pub fn sample(&self, entity_id: i32, render_ms: f32) -> Option<[f32; 3]> {
        let q = self.tracks.get(&entity_id)?;
        let first = q.front()?;
        let last = q.back()?;
        if render_ms <= first.server_ms as f32 {
            return Some(first.pos);
        }
        if render_ms >= last.server_ms as f32 {
            return Some(last.pos);
        }
        for i in 1..q.len() {
            let a = &q[i - 1];
            let b = &q[i];
            if render_ms <= b.server_ms as f32 {
                let span = (b.server_ms.saturating_sub(a.server_ms)).max(1) as f32;
                let t = ((render_ms - a.server_ms as f32) / span).clamp(0.0, 1.0);
                return Some([
                    a.pos[0] + (b.pos[0] - a.pos[0]) * t,
                    a.pos[1] + (b.pos[1] - a.pos[1]) * t,
                    a.pos[2] + (b.pos[2] - a.pos[2]) * t,
                ]);
            }
        }
        Some(last.pos)
    }

    pub fn remove(&mut self, entity_id: i32) {
        self.tracks.remove(&entity_id);
    }
}
