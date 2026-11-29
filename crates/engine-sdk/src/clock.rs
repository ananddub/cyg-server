//! Colyseus-style deterministic `RoomClock` (`set_timeout` / `set_interval`) for WASM rooms.

use smallvec::SmallVec;

use crate::ctx::RoomContext;

/// Opaque handle returned by [`RoomClock::set_timeout`] and [`RoomClock::set_interval`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerId(u64);

struct Timer<S> {
    id: TimerId,
    fire_at_ms: f64,
    interval_ms: Option<f64>,
    cb: Box<dyn FnMut(&mut S, &RoomContext)>,
    cancelled: bool,
}

/// Deterministic in-room timer scheduler driven by `on_tick`.
///
/// Uses `SmallVec` inline storage (0 Vec heap allocations up to 8 timers) and an `O(1)`
/// `next_due_ms` fast path so non-firing ticks skip scanning timers completely.
pub struct RoomClock<S = ()> {
    elapsed_ms: f64,
    next_due_ms: f64,
    next_id: u64,
    timers: SmallVec<[Timer<S>; 8]>,
    pending: SmallVec<[Timer<S>; 4]>,
    ticking: bool,
}

impl<S> Default for RoomClock<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> RoomClock<S> {
    pub fn new() -> Self {
        Self {
            elapsed_ms: 0.0,
            next_due_ms: f64::INFINITY,
            next_id: 1,
            timers: SmallVec::new(),
            pending: SmallVec::new(),
            ticking: false,
        }
    }

    /// Total milliseconds elapsed since this clock was created.
    #[inline]
    pub fn elapsed_ms(&self) -> f64 {
        self.elapsed_ms
    }

    /// Number of currently scheduled (non-cancelled) timers.
    #[inline]
    pub fn len(&self) -> usize {
        self.timers.iter().filter(|t| !t.cancelled).count() + self.pending.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Schedule a one-shot callback after `delay_ms` milliseconds.
    pub fn set_timeout(
        &mut self,
        delay_ms: f64,
        cb: impl FnMut(&mut S, &RoomContext) + 'static,
    ) -> TimerId {
        self.schedule(delay_ms.max(0.0), None, cb)
    }

    /// Schedule a repeating callback every `interval_ms` milliseconds.
    pub fn set_interval(
        &mut self,
        interval_ms: f64,
        cb: impl FnMut(&mut S, &RoomContext) + 'static,
    ) -> TimerId {
        let period = interval_ms.max(1.0);
        self.schedule(period, Some(period), cb)
    }

    fn schedule(
        &mut self,
        delay_ms: f64,
        interval_ms: Option<f64>,
        cb: impl FnMut(&mut S, &RoomContext) + 'static,
    ) -> TimerId {
        let id = TimerId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        let fire_at_ms = self.elapsed_ms + delay_ms;
        let timer = Timer {
            id,
            fire_at_ms,
            interval_ms,
            cb: Box::new(cb),
            cancelled: false,
        };
        if self.ticking {
            self.pending.push(timer);
        } else {
            if fire_at_ms < self.next_due_ms {
                self.next_due_ms = fire_at_ms;
            }
            self.timers.push(timer);
        }
        id
    }

    /// Cancel a scheduled timer by its [`TimerId`]. Returns `true` if found and active.
    pub fn cancel(&mut self, id: TimerId) -> bool {
        for t in &mut self.timers {
            if t.id == id && !t.cancelled {
                t.cancelled = true;
                return true;
            }
        }
        if let Some(pos) = self.pending.iter().position(|t| t.id == id && !t.cancelled) {
            self.pending.remove(pos);
            return true;
        }
        false
    }

    /// Remove all scheduled timers.
    pub fn clear(&mut self) {
        self.timers.clear();
        self.pending.clear();
        self.next_due_ms = f64::INFINITY;
    }

    /// Advance the clock by `dt_ms` milliseconds and fire any due timers.
    #[inline]
    pub fn tick(&mut self, state: &mut S, ctx: &RoomContext, dt_ms: f64) {
        if dt_ms <= 0.0 || !dt_ms.is_finite() {
            return;
        }
        self.elapsed_ms += dt_ms;
        if self.elapsed_ms < self.next_due_ms {
            return;
        }
        self.tick_due(state, ctx);
    }

    #[cold]
    fn tick_due(&mut self, state: &mut S, ctx: &RoomContext) {
        self.ticking = true;
        let now = self.elapsed_ms;
        let mut next_due = f64::INFINITY;
        let mut any_cancelled = false;

        for t in &mut self.timers {
            if t.cancelled {
                any_cancelled = true;
                continue;
            }
            if t.fire_at_ms <= now {
                if let Some(period) = t.interval_ms {
                    while t.fire_at_ms <= now {
                        (t.cb)(state, ctx);
                        t.fire_at_ms += period;
                    }
                    if t.fire_at_ms < next_due {
                        next_due = t.fire_at_ms;
                    }
                } else {
                    (t.cb)(state, ctx);
                    t.cancelled = true;
                    any_cancelled = true;
                }
            } else if t.fire_at_ms < next_due {
                next_due = t.fire_at_ms;
            }
        }

        self.ticking = false;
        if any_cancelled {
            self.timers.retain(|t| !t.cancelled);
        }
        if !self.pending.is_empty() {
            for t in &self.pending {
                if t.fire_at_ms < next_due {
                    next_due = t.fire_at_ms;
                }
            }
            self.timers.extend(self.pending.drain(..));
        }
        self.next_due_ms = next_due;
    }
}

struct RoomClockState {
    clock: RoomClock<()>,
    fired: SmallVec<[TimerId; 8]>,
}

impl RoomClockState {
    fn new() -> Self {
        Self {
            clock: RoomClock::new(),
            fired: SmallVec::new(),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod clock_storage {
    use std::cell::UnsafeCell;
    use super::RoomClockState;

    struct SyncCell(UnsafeCell<Option<RoomClockState>>);
    unsafe impl Sync for SyncCell {}

    static CLOCK: SyncCell = SyncCell(UnsafeCell::new(None));

    pub(super) fn with_clock<R>(f: impl FnOnce(&mut RoomClockState) -> R) -> R {
        // SAFETY: wasm32 guest execution is single-threaded.
        let slot = unsafe { &mut *CLOCK.0.get() };
        f(slot.get_or_insert_with(RoomClockState::new))
    }

    pub(super) fn push_fired(id: super::TimerId) {
        with_clock(|s| s.fired.push(id));
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod clock_storage {
    use std::cell::RefCell;
    use super::RoomClockState;

    thread_local! {
        static CLOCK: RefCell<RoomClockState> = RefCell::new(RoomClockState::new());
    }

    pub(super) fn with_clock<R>(f: impl FnOnce(&mut RoomClockState) -> R) -> R {
        CLOCK.with(|c| f(&mut c.borrow_mut()))
    }

    pub(super) fn push_fired(id: super::TimerId) {
        CLOCK.with(|c| c.borrow_mut().fired.push(id));
    }
}

/// Room-scoped timer handle exposed via [`RoomContext::clock`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ClockCtx;

impl ClockCtx {
    #[inline]
    pub fn elapsed_ms(&self) -> f64 {
        clock_storage::with_clock(|s| s.clock.elapsed_ms())
    }

    #[inline]
    pub fn len(&self) -> usize {
        clock_storage::with_clock(|s| s.clock.len())
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        clock_storage::with_clock(|s| s.clock.is_empty())
    }

    /// Schedule a one-shot callback after `delay_ms` milliseconds.
    pub fn set_timeout(
        &self,
        delay_ms: f64,
        mut cb: impl FnMut(&RoomContext) + 'static,
    ) -> TimerId {
        clock_storage::with_clock(|s| s.clock.set_timeout(delay_ms, move |(), ctx| cb(ctx)))
    }

    /// Schedule a repeating callback every `interval_ms` milliseconds.
    pub fn set_interval(
        &self,
        interval_ms: f64,
        mut cb: impl FnMut(&RoomContext) + 'static,
    ) -> TimerId {
        clock_storage::with_clock(|s| s.clock.set_interval(interval_ms, move |(), ctx| cb(ctx)))
    }

    /// Schedule a one-shot timer that invokes [`crate::GameRoom::on_timer`] after `delay_ms`.
    pub fn after(&self, delay_ms: f64) -> TimerId {
        clock_storage::with_clock(|s| {
            let id = TimerId(s.clock.next_id);
            s.clock
                .set_timeout(delay_ms, move |(), _| clock_storage::push_fired(id))
        })
    }

    /// Schedule a repeating timer that invokes [`crate::GameRoom::on_timer`] every `interval_ms`.
    pub fn every(&self, interval_ms: f64) -> TimerId {
        clock_storage::with_clock(|s| {
            let id = TimerId(s.clock.next_id);
            s.clock
                .set_interval(interval_ms, move |(), _| clock_storage::push_fired(id))
        })
    }

    #[inline]
    pub fn cancel(&self, id: TimerId) -> bool {
        clock_storage::with_clock(|s| s.clock.cancel(id))
    }

    #[inline]
    pub fn clear(&self) {
        clock_storage::with_clock(|s| {
            s.clock.clear();
            s.fired.clear();
        });
    }
}

/// Advance the room clock by `dt_ms` and dispatch any `after`/`every` timers to `on_timer`.
#[doc(hidden)]
pub fn tick_room_clock(dt_ms: f64, mut on_timer: impl FnMut(TimerId)) {
    let mut clock = clock_storage::with_clock(|s| {
        let c = std::mem::take(&mut s.clock);
        if dt_ms > 0.0 && dt_ms.is_finite() {
            s.clock.elapsed_ms = c.elapsed_ms + dt_ms;
        } else {
            s.clock.elapsed_ms = c.elapsed_ms;
        }
        s.clock.next_id = c.next_id;
        c
    });
    clock.tick(&mut (), &RoomContext, dt_ms);
    let fired = clock_storage::with_clock(|s| {
        if !s.clock.timers.is_empty() {
            for t in s.clock.timers.drain(..) {
                if !t.cancelled && t.fire_at_ms < clock.next_due_ms {
                    clock.next_due_ms = t.fire_at_ms;
                }
                clock.timers.push(t);
            }
        }
        clock.next_id = clock.next_id.max(s.clock.next_id);
        s.clock = clock;
        std::mem::take(&mut s.fired)
    });
    for id in fired {
        on_timer(id);
    }
}

/// Reset the room clock (used on room creation / tests).
#[doc(hidden)]
pub fn reset_room_clock() {
    clock_storage::with_clock(|s| {
        s.clock = RoomClock::new();
        s.fired.clear();
    });
}
