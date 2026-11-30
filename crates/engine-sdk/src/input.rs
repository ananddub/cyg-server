//! Netcode primitives: sanitized client [`Input`]s, a per-client monotonic input ring buffer,
//! and a [`RewindRing`] for lag-compensated historical queries (500 ms cap).

use std::collections::VecDeque;
use std::fmt;

use rustc_hash::FxHashMap;

use crate::client::Client;

/// Why an input was refused by [`Input::sanitize`] or the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reject(pub &'static str);

impl fmt::Display for Reject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "input rejected: {}", self.0)
    }
}
impl std::error::Error for Reject {}

/// A client command that must be validated (clamped / range-checked) before it touches the sim.
pub trait Input {
    /// Normalise in place (e.g. clamp axes); return `Err` to drop the input entirely.
    fn sanitize(&mut self) -> Result<(), Reject>;
}

/// Outcome of a refused [`InputBuffer::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushError {
    /// Sequence number is not greater than the newest accepted one (replay / reorder).
    Stale,
    Rejected(Reject),
}

/// Default per-client buffer depth (ticks of backlog tolerated).
pub const DEFAULT_INPUT_CAPACITY: usize = 64;

/// Bounded ring of `(seq, input)` with strictly monotonic sequence numbers.
#[derive(Debug, Clone)]
pub struct InputBuffer<T> {
    queue: VecDeque<(u32, T)>,
    cap: usize,
    last_pushed: Option<u32>,
    ack_seq: u32,
    ack_tick: u32,
}

impl<T: Input> Default for InputBuffer<T> {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_INPUT_CAPACITY)
    }
}

impl<T: Input> InputBuffer<T> {
    pub fn with_capacity(cap: usize) -> Self {
        let cap = cap.max(1);
        Self { queue: VecDeque::with_capacity(cap), cap, last_pushed: None, ack_seq: 0, ack_tick: 0 }
    }

    /// Sanitize and enqueue. Drops the oldest entry when full.
    pub fn push(&mut self, seq: u32, mut input: T) -> Result<(), PushError> {
        if self.last_pushed.is_some_and(|l| seq <= l) {
            return Err(PushError::Stale);
        }
        input.sanitize().map_err(PushError::Rejected)?;
        if self.queue.len() == self.cap {
            self.queue.pop_front();
        }
        self.queue.push_back((seq, input));
        self.last_pushed = Some(seq);
        Ok(())
    }

    /// Consume the oldest input for `tick`, advancing the ack header values.
    pub fn pop(&mut self, tick: u32) -> Option<(u32, T)> {
        let (seq, input) = self.queue.pop_front()?;
        self.ack_seq = seq;
        self.ack_tick = tick;
        Some((seq, input))
    }

    /// Highest sequence consumed so far (monotonic); goes into the state-delta header.
    pub fn ack_seq(&self) -> u32 {
        self.ack_seq
    }
    /// Tick at which [`Self::ack_seq`] was applied.
    pub fn ack_tick(&self) -> u32 {
        self.ack_tick
    }
    pub fn len(&self) -> usize {
        self.queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// Input buffers keyed by player id.
#[derive(Debug, Clone)]
pub struct ClientInputs<T> {
    bufs: FxHashMap<i32, InputBuffer<T>>,
}

impl<T> Default for ClientInputs<T> {
    fn default() -> Self {
        Self { bufs: FxHashMap::default() }
    }
}

impl<T: Input> ClientInputs<T> {
    pub fn push(&mut self, client: Client, seq: u32, input: T) -> Result<(), PushError> {
        self.bufs.entry(client.id()).or_default().push(seq, input)
    }
    pub fn pop(&mut self, client: Client, tick: u32) -> Option<(u32, T)> {
        self.bufs.get_mut(&client.id())?.pop(tick)
    }
    /// `(ack_seq, ack_tick)` for the state delta header of `client`.
    pub fn ack(&self, client: Client) -> (u32, u32) {
        self.bufs.get(&client.id()).map_or((0, 0), |b| (b.ack_seq(), b.ack_tick()))
    }
    pub fn remove(&mut self, client: Client) {
        self.bufs.remove(&client.id());
    }
}

/// Maximum lag compensation window.
pub const MAX_REWIND_MS: f32 = 500.0;

/// Per-client history ring of `T` (one entry per tick) for lag-compensated queries.
#[derive(Debug, Clone)]
pub struct RewindRing<T> {
    tick_rate: f32,
    cap: usize,
    hist: FxHashMap<i32, VecDeque<(u32, T)>>,
}

impl<T: Clone> RewindRing<T> {
    pub fn new(tick_rate: u32) -> Self {
        let tick_rate = tick_rate.max(1) as f32;
        let cap = (MAX_REWIND_MS / 1000.0 * tick_rate).ceil() as usize + 1;
        Self { tick_rate, cap, hist: FxHashMap::default() }
    }

    pub fn record(&mut self, client: Client, tick: u32, value: T) {
        let q = self.hist.entry(client.id()).or_default();
        if q.len() == self.cap {
            q.pop_front();
        }
        q.push_back((tick, value));
    }

    /// State of `client` `lag_ms` before `now_tick` (clamped to 500 ms, nearest recorded tick at or before).
    pub fn at_lag(&self, client: Client, now_tick: u32, lag_ms: f32) -> Option<&T> {
        let lag = lag_ms.clamp(0.0, MAX_REWIND_MS);
        let back = (lag / 1000.0 * self.tick_rate).round() as u32;
        let target = now_tick.saturating_sub(back);
        self.hist.get(&client.id())?.iter().rev().find(|(t, _)| *t <= target).map(|(_, v)| v)
    }

    /// Rewind by the client's measured RTT (host call; wasm guests only).
    pub fn rewind(&self, client: Client, now_tick: u32) -> Option<&T> {
        self.at_lag(client, now_tick, client.rtt())
    }

    pub fn remove(&mut self, client: Client) {
        self.hist.remove(&client.id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Mv(f32);
    impl Input for Mv {
        fn sanitize(&mut self) -> Result<(), Reject> {
            if self.0.is_nan() {
                return Err(Reject("nan"));
            }
            self.0 = self.0.clamp(-1.0, 1.0);
            Ok(())
        }
    }

    #[test]
    fn sanitizes_and_clamps() {
        let mut b = InputBuffer::<Mv>::default();
        b.push(1, Mv(5.0)).unwrap();
        assert_eq!(b.push(2, Mv(f32::NAN)), Err(PushError::Rejected(Reject("nan"))));
        assert_eq!(b.pop(10), Some((1, Mv(1.0))));
    }

    #[test]
    fn monotonic_and_ack() {
        let mut b = InputBuffer::<Mv>::default();
        b.push(3, Mv(0.1)).unwrap();
        assert_eq!(b.push(3, Mv(0.2)), Err(PushError::Stale));
        assert_eq!(b.push(2, Mv(0.2)), Err(PushError::Stale));
        b.push(5, Mv(0.3)).unwrap();
        assert_eq!(b.ack_seq(), 0);
        b.pop(7);
        assert_eq!((b.ack_seq(), b.ack_tick()), (3, 7));
        b.pop(8);
        assert_eq!((b.ack_seq(), b.ack_tick()), (5, 8));
        assert!(b.pop(9).is_none());
        assert_eq!(b.ack_seq(), 5);
    }

    #[test]
    fn ring_drops_oldest() {
        let mut b = InputBuffer::<Mv>::with_capacity(2);
        for s in 1..=3 {
            b.push(s, Mv(0.0)).unwrap();
        }
        assert_eq!(b.len(), 2);
        assert_eq!(b.pop(0).unwrap().0, 2);
    }

    #[test]
    fn per_client_isolation() {
        let mut c = ClientInputs::<Mv>::default();
        c.push(Client::new(1), 1, Mv(0.0)).unwrap();
        c.push(Client::new(2), 1, Mv(0.0)).unwrap();
        c.pop(Client::new(1), 4);
        assert_eq!(c.ack(Client::new(1)), (1, 4));
        assert_eq!(c.ack(Client::new(2)), (0, 0));
    }

    #[test]
    fn rewind_caps_at_500ms() {
        let mut r = RewindRing::<i32>::new(20);
        for t in 0..100u32 {
            r.record(Client::new(1), t, t as i32);
        }
        // 100 ms @ 20Hz = 2 ticks back
        assert_eq!(r.at_lag(Client::new(1), 99, 100.0), Some(&97));
        // huge lag clamps to 500ms = 10 ticks
        assert_eq!(r.at_lag(Client::new(1), 99, 10_000.0), Some(&89));
        assert_eq!(r.at_lag(Client::new(9), 99, 0.0), None);
    }
}
