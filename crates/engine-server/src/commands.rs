//! Each player's queue of numbered commands: a small jitter buffer handing the
//! room one command a tick.

use engine_core::{PlayerInput, PlayerInputBuffer};
use smallvec::SmallVec;

use engine_constants::server::{
    MAX_COMMAND_BACKLOG as MAX_BACKLOG, MAX_COMMAND_GAP_HOLD_TICKS as MAX_GAP_HOLD, MAX_COMMAND_CREDIT as MAX_CREDIT,
    MAX_COMMANDS_PER_TICK as MAX_PER_TICK, TARGET_COMMAND_BACKLOG as TARGET_BACKLOG,
};

pub struct CommandQueue {
    buffer: PlayerInputBuffer,
    credit: u32,
    /// Ticks spent waiting for a missing number at the head of the queue.
    gap_ticks: u32,
    /// Frames received in the current one-second window.
    frames: u32,
    window_start_ms: u64,
}

impl CommandQueue {
    pub fn new() -> Self {
        Self {
            buffer: PlayerInputBuffer::new(MAX_BACKLOG),
            credit: 1,
            gap_ticks: 0,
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
            // A number is missing: it may only be late (arrival jitter), and running its
            // successor now would drop it for good while the client assumes it ran. Wait a
            // few ticks, then give up on it.
            if self.buffer.gap_before_head() {
                if self.gap_ticks >= MAX_GAP_HOLD {
                    self.gap_ticks = 0;
                } else {
                    self.gap_ticks += 1;
                    break;
                }
            } else {
                self.gap_ticks = 0;
            }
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
    fn a_late_command_runs_in_order_instead_of_being_dropped() {
        let mut queue = CommandQueue::new();
        queue.push(1, 0.0, b"");
        assert_eq!(numbers(&mut queue), [1]);
        // 3 overtakes 2 on the way in
        queue.push(3, 0.0, b"");
        assert_eq!(numbers(&mut queue), [] as [u64; 0]);
        queue.push(2, 0.0, b"");
        assert_eq!(numbers(&mut queue), [2]);
        assert_eq!(numbers(&mut queue), [3]);
    }

    #[test]
    fn a_command_that_never_comes_is_given_up_on() {
        let mut queue = CommandQueue::new();
        queue.push(1, 0.0, b"");
        assert_eq!(numbers(&mut queue), [1]);
        queue.push(3, 0.0, b"");
        let mut held = 0;
        let ran = loop {
            let ran = numbers(&mut queue);
            if !ran.is_empty() {
                break ran;
            }
            held += 1;
            assert!(held <= MAX_GAP_HOLD as usize + 1, "held forever");
        };
        assert_eq!(ran, [3]);
        assert_eq!(held, MAX_GAP_HOLD as usize);
    }

    #[test]
    fn jittered_arrival_never_loses_a_command() {
        // Every pair of neighbours swaps on arrival: all 200 still run, in order.
        let mut queue = CommandQueue::new();
        let mut ran = Vec::new();
        for n in (1..=200u32).step_by(2) {
            queue.push(n + 1, 0.0, b"");
            ran.extend(numbers(&mut queue));
            queue.push(n, 0.0, b"");
            ran.extend(numbers(&mut queue));
        }
        for _ in 0..10 {
            ran.extend(numbers(&mut queue));
        }
        assert_eq!(ran, (1..=200u64).collect::<Vec<_>>());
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

/// Stateful model check: the real queue against a plain sorted `VecDeque` reference that
/// restates the documented rules (dedupe, drop-already-run, bounded backlog that sheds the
/// oldest, credit-limited release, bounded wait on a missing number) with none of the
/// buffer's own code.
#[cfg(test)]
mod model_tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::VecDeque;

    #[derive(Debug, Clone)]
    enum Action {
        /// A command arrives (`number`, payload byte).
        Push(u32, u8),
        /// A server tick runs.
        Tick,
        /// Time passes in the connection with no tick (frame rate window).
        Frame(u64, u32),
    }

    /// Reference implementation.
    struct Model {
        queue: VecDeque<(u64, u8)>,
        last: u64,
        consumed_any: bool,
        credit: u32,
        gap_ticks: u32,
    }

    impl Model {
        fn new() -> Self {
            Self { queue: VecDeque::new(), last: 0, consumed_any: false, credit: 1, gap_ticks: 0 }
        }

        fn push(&mut self, number: u32, byte: u8) {
            let n = u64::from(number);
            if self.consumed_any && n <= self.last {
                return;
            }
            if self.queue.iter().any(|&(q, _)| q == n) {
                return;
            }
            if self.queue.len() >= MAX_BACKLOG {
                // full: a number older than everything queued is the one to refuse
                if n < self.queue.front().unwrap().0 {
                    return;
                }
                self.queue.pop_front();
            }
            self.queue.push_back((n, byte));
            self.queue.make_contiguous().sort_by_key(|&(q, _)| q);
        }

        fn tick(&mut self) -> Vec<(u64, u8)> {
            self.credit = (self.credit + 1).min(MAX_CREDIT);
            let mut due = Vec::new();
            while self.credit > 0
                && due.len() < MAX_PER_TICK
                && (due.is_empty() || self.queue.len() > TARGET_BACKLOG)
            {
                let gap = self.queue.front().is_some_and(|&(q, _)| q > self.last + 1);
                if gap {
                    if self.gap_ticks >= MAX_GAP_HOLD {
                        self.gap_ticks = 0;
                    } else {
                        self.gap_ticks += 1;
                        break;
                    }
                } else {
                    self.gap_ticks = 0;
                }
                let Some((q, byte)) = self.queue.pop_front() else { break };
                self.last = q;
                self.consumed_any = true;
                self.credit -= 1;
                due.push((q, byte));
            }
            due
        }
    }

    /// Numbers biased toward a sliding window (so gaps, reorders and repeats are common),
    /// with the extremes thrown in.
    fn number() -> impl Strategy<Value = u32> {
        prop_oneof![
            8 => 0u32..24,
            4 => 24u32..80,
            1 => Just(u32::MAX),
            1 => Just(0u32),
            1 => (u32::MAX - 3)..=u32::MAX,
        ]
    }

    fn action() -> impl Strategy<Value = Action> {
        prop_oneof![
            6 => (number(), any::<u8>()).prop_map(|(n, b)| Action::Push(n, b)),
            5 => Just(Action::Tick),
            1 => (0u64..5_000, 0u32..8).prop_map(|(t, n)| Action::Frame(t, n)),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1024))]

        #[test]
        fn queue_matches_reference(actions in proptest::collection::vec(action(), 0..300)) {
            let mut real = CommandQueue::new();
            let mut model = Model::new();
            let mut ran: Vec<u64> = Vec::new();
            let mut pushed: std::collections::HashMap<u64, Vec<u8>> = Default::default();
            // frame window model
            let (mut w_start, mut w_frames) = (0u64, 0u32);

            for a in actions {
                match a {
                    Action::Push(n, b) => {
                        real.push(n, 0.0, &[b]);
                        model.push(n, b);
                        pushed.entry(u64::from(n)).or_default().push(b);
                    }
                    Action::Tick => {
                        let got: Vec<(u64, u8)> =
                            real.take_tick().iter().map(|c| (c.seq, c.data[0])).collect();
                        let want = model.tick();
                        prop_assert_eq!(&got, &want);
                        prop_assert!(got.len() <= MAX_PER_TICK);
                        for (s, b) in got {
                            // a command that runs is one that was sent, with its own payload
                            prop_assert!(pushed.get(&s).is_some_and(|v| v.contains(&b)));
                            ran.push(s);
                        }
                    }
                    Action::Frame(now, per_second) => {
                        let ok = real.allow_frame(now, per_second);
                        if now.saturating_sub(w_start) >= 1_000 {
                            w_start = now;
                            w_frames = 0;
                        }
                        w_frames = w_frames.saturating_add(1);
                        prop_assert_eq!(ok, w_frames <= per_second);
                    }
                }
                // bounded memory, and the same backlog as the reference
                prop_assert!(real.buffer.pending_count() <= MAX_BACKLOG);
                prop_assert_eq!(real.buffer.pending_count(), model.queue.len());
                prop_assert_eq!(real.buffer.last_consumed_seq(), model.last);
            }
            // never run twice, never run backwards
            prop_assert!(ran.windows(2).all(|w| w[0] < w[1]), "ran out of order: {ran:?}");
        }

        /// Reordering within the hold window loses nothing: a stream delivered in blocks of
        /// `window` shuffled numbers, with a tick between arrivals, runs every command in
        /// order. (The gap-hold exists for exactly this.)
        #[test]
        fn bounded_reordering_loses_nothing(
            total in 1u32..120,
            swaps in proptest::collection::vec(any::<bool>(), 120),
        ) {
            let mut order: Vec<u32> = (1..=total).collect();
            for (i, &s) in swaps.iter().enumerate() {
                // swap only neighbours: displacement of one place is within the hold
                if s && i + 1 < order.len() && i % 2 == 0 {
                    order.swap(i, i + 1);
                }
            }
            let mut q = CommandQueue::new();
            let mut ran = Vec::new();
            for n in order {
                q.push(n, 0.0, b"");
                ran.extend(q.take_tick().iter().map(|c| c.seq));
            }
            for _ in 0..16 {
                ran.extend(q.take_tick().iter().map(|c| c.seq));
            }
            prop_assert_eq!(ran, (1..=u64::from(total)).collect::<Vec<_>>());
        }

        /// A permanently missing number is skipped after the hold, never blocking forever,
        /// whatever follows it.
        #[test]
        fn a_lost_command_never_stalls_the_queue(lost in 2u32..40, tail in 1u32..30) {
            let mut q = CommandQueue::new();
            for n in 1..lost {
                q.push(n, 0.0, b"");
            }
            for n in lost + 1..=lost + tail {
                q.push(n, 0.0, b"");
            }
            let mut ran = Vec::new();
            for _ in 0..(lost + tail + 2 * MAX_GAP_HOLD + 8) {
                ran.extend(q.take_tick().iter().map(|c| c.seq));
            }
            let expect: Vec<u64> = (1..=u64::from(lost + tail)).filter(|&n| n != u64::from(lost)).collect();
            // the backlog cap may have shed the oldest of a very long stream
            prop_assert!(ran.windows(2).all(|w| w[0] < w[1]));
            prop_assert!(!ran.contains(&u64::from(lost)));
            prop_assert_eq!(ran.last(), expect.last(), "queue drained past the gap: {:?}", ran);
        }
    }
}
