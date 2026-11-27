//! Each player's queue of numbered commands: a small jitter buffer handing the
//! room one command a tick.

use engine_core::{PlayerInput, PlayerInputBuffer};
use smallvec::SmallVec;

/// Commands kept waiting; older ones are discarded beyond this.
const MAX_BACKLOG: usize = 32;
/// With more than this still waiting, an extra command runs to catch up.
const TARGET_BACKLOG: usize = 2;
/// Ticks a player may be ahead: one is earned each tick, so over time nobody runs
/// more than one command a tick, however fast they send.
const MAX_CREDIT: u32 = 8;
/// Commands run in one tick at most.
const MAX_PER_TICK: usize = 4;

pub(crate) struct CommandQueue {
    buffer: PlayerInputBuffer,
    credit: u32,
    /// Frames received in the current one-second window.
    frames: u32,
    window_start_ms: u64,
}

impl CommandQueue {
    pub fn new() -> Self {
        Self {
            buffer: PlayerInputBuffer::new(MAX_BACKLOG),
            credit: 1,
            frames: 0,
            window_start_ms: 0,
        }
    }

    /// Whether another frame may be read this second.
    pub fn allow_frame(&mut self, now_ms: u64, per_second: u32) -> bool {
        if now_ms.saturating_sub(self.window_start_ms) >= 1_000 {
            self.window_start_ms = now_ms;
            self.frames = 0;
        }
        self.frames = self.frames.saturating_add(1);
        self.frames <= per_second
    }

    /// Queue a command that arrived at server time `arrived_ms`. Repeats and
    /// commands older than ones already run are ignored.
    pub fn push(&mut self, number: u32, arrived_ms: f64, data: &[u8]) {
        self.buffer
            .push(PlayerInput::new(u64::from(number), arrived_ms, data));
    }

    /// The commands to run in this tick, in order.
    pub fn take_tick(&mut self) -> SmallVec<[PlayerInput; MAX_PER_TICK]> {
        self.credit = (self.credit + 1).min(MAX_CREDIT);
        let mut due = SmallVec::new();
        while self.credit > 0
            && due.len() < MAX_PER_TICK
            && (due.is_empty() || self.buffer.pending_count() > TARGET_BACKLOG)
        {
            let Some(command) = self.buffer.consume() else {
                break;
            };
            self.credit -= 1;
            due.push(command);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(queue: &mut CommandQueue) -> Vec<u64> {
        queue.take_tick().iter().map(|c| c.seq).collect()
    }

    #[test]
    fn one_command_runs_each_tick_in_order() {
        let mut queue = CommandQueue::new();
        queue.push(2, 0.0, b"b");
        queue.push(1, 0.0, b"a");
        queue.push(2, 0.0, b"again");
        assert_eq!(numbers(&mut queue), [1]);
        queue.push(1, 0.0, b"late repeat");
        assert_eq!(numbers(&mut queue), [2]);
        assert_eq!(numbers(&mut queue), [] as [u64; 0]);
    }

    #[test]
    fn a_backlog_is_worked_off_faster() {
        let mut queue = CommandQueue::new();
        // Time passes without commands, as in a stalled connection.
        for _ in 0..10 {
            queue.take_tick();
        }
        for number in 1..=8 {
            queue.push(number, 0.0, b"");
        }
        assert_eq!(numbers(&mut queue), [1, 2, 3, 4]);
        assert_eq!(numbers(&mut queue), [5, 6]);
        assert_eq!(numbers(&mut queue), [7]);
        assert_eq!(numbers(&mut queue), [8]);
    }

    #[test]
    fn sending_faster_than_the_tick_rate_gains_nothing() {
        let mut queue = CommandQueue::new();
        let mut sent = 0;
        let mut ran = 0;
        for _ in 0..600 {
            // A client claiming three times the tick rate.
            for _ in 0..3 {
                sent += 1;
                queue.push(sent, 0.0, b"");
            }
            ran += queue.take_tick().len();
        }
        assert!(ran <= 600 + MAX_CREDIT as usize, "{ran} ran in 600 ticks");
    }

    #[test]
    fn frames_are_limited_per_second() {
        let mut queue = CommandQueue::new();
        assert!((0..5).all(|_| queue.allow_frame(10, 5)));
        assert!(!queue.allow_frame(900, 5));
        assert!(queue.allow_frame(1_200, 5));
    }
}
