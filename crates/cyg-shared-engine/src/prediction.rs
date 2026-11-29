//! Shared deterministic simulation trait and client-side prediction / server-ack replay buffer.

use std::collections::VecDeque;

/// Maximum unacknowledged inputs retained for client rollback/replay.
pub const DEFAULT_MAX_PENDING_INPUTS: usize = 256;

/// Single-source-of-truth simulation step implemented once in the user's shared crate
/// and executed identically on both server (`engine-sdk`) and client (`cyg-client` / `cyg-web`).
pub trait SimStep<S, I> {
    fn step(&self, state: &mut S, input: &I, dt_sec: f32);
}

impl<F, S, I> SimStep<S, I> for F
where
    F: Fn(&mut S, &I, f32),
{
    fn step(&self, state: &mut S, input: &I, dt_sec: f32) {
        self(state, input, dt_sec);
    }
}

/// Timestamped input entry queued while waiting for server acknowledgment.
#[derive(Debug, Clone)]
pub struct PendingInput<I> {
    pub seq: u32,
    pub dt_sec: f32,
    pub input: I,
}

/// Result of reconciling predicted client state against an authoritative server snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// Authoritative state + unacked replay matched within tolerance (or no pending inputs).
    Matched { replayed_steps: usize },
    /// Client state was corrected to authoritative snapshot + replayed unacked inputs.
    Corrected { replayed_steps: usize },
}

/// Sequence-numbered input buffer for client-side prediction and server reconciliation.
#[derive(Debug, Clone)]
pub struct InputBuffer<I> {
    pending: VecDeque<PendingInput<I>>,
    max_pending: usize,
    last_acked_seq: u32,
}

impl<I> Default for InputBuffer<I> {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PENDING_INPUTS)
    }
}

impl<I> InputBuffer<I> {
    #[must_use]
    pub fn new(max_pending: usize) -> Self {
        Self {
            pending: VecDeque::with_capacity(max_pending.min(1024)),
            max_pending: max_pending.max(1),
            last_acked_seq: 0,
        }
    }

    /// Record a locally predicted input with its outbound command `seq`.
    pub fn push(&mut self, seq: u32, dt_sec: f32, input: I) {
        if self.pending.len() >= self.max_pending {
            self.pending.pop_front();
        }
        self.pending.push_back(PendingInput { seq, dt_sec, input });
    }

    /// Drop all inputs with `seq <= ack_seq` (handling wrapping `u32` sequence numbers).
    pub fn ack(&mut self, ack_seq: u32) {
        self.last_acked_seq = ack_seq;
        while let Some(front) = self.pending.front() {
            if seq_le(front.seq, ack_seq) {
                self.pending.pop_front();
            } else {
                break;
            }
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    #[must_use]
    pub const fn last_acked_seq(&self) -> u32 {
        self.last_acked_seq
    }

    /// Iterates remaining unacknowledged inputs in send order.
    pub fn iter(&self) -> impl Iterator<Item = &PendingInput<I>> {
        self.pending.iter()
    }
}

/// Reconcile a predicted client state `current` against an authoritative server snapshot `auth`,
/// replaying all unacknowledged inputs `> ack_seq` using `sim` and comparing via `within_tolerance`.
pub fn reconcile<S, I, Sim, Tol>(
    current: &mut S,
    auth: S,
    ack_seq: u32,
    buffer: &mut InputBuffer<I>,
    sim: &Sim,
    within_tolerance: Tol,
) -> ReconcileOutcome
where
    Sim: SimStep<S, I>,
    Tol: FnOnce(&S, &S) -> bool,
{
    buffer.ack(ack_seq);
    let mut candidate = auth;
    let mut replayed = 0;
    for item in buffer.iter() {
        sim.step(&mut candidate, &item.input, item.dt_sec);
        replayed += 1;
    }
    if within_tolerance(current, &candidate) {
        ReconcileOutcome::Matched {
            replayed_steps: replayed,
        }
    } else {
        *current = candidate;
        ReconcileOutcome::Corrected {
            replayed_steps: replayed,
        }
    }
}

#[inline]
const fn seq_le(a: u32, b: u32) -> bool {
    // Half-space wrapping comparison for u32 sequence numbers.
    (b.wrapping_sub(a) as i32) >= 0
}
