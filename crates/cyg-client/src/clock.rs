//! Estimating the server's clock, with no clock or I/O of its own.
//!
//! The client sends a ping when [`ServerClock::ping_due`] says so and reports each
//! answer, which carries the server's time. As in NTP, the answer with the
//! shortest round trip among the latest few is the most accurate: the server read
//! its clock close to the middle of that round trip.

use std::collections::VecDeque;

/// Ping nonces of the clock; the server reads them too.
pub use engine_webrtc_protocol::{CLOCK_NONCE, is_clock_nonce};
const NONCE_MASK: u32 = 0x00FF_FFFF;
/// A new connection samples quickly this many times, then settles down.
const BURST_PINGS: u32 = 6;
const BURST_INTERVAL_MS: f64 = 100.0;
const INTERVAL_MS: f64 = 2_000.0;
/// Samples the estimate is chosen from.
const WINDOW: usize = 8;
/// Pings whose answers are still awaited.
const MAX_PENDING: usize = 8;
/// Share of elapsed time by which the estimate may be steered towards a new
/// figure, so that the clock never runs backwards.
const SLEW: f64 = 0.05;
/// A larger error is corrected at once.
const SNAP_MS: f64 = 250.0;
const WRAP: f64 = 4_294_967_296.0;

#[derive(Debug, Clone, Copy)]
struct Sample {
    round_trip: f64,
    /// Server time minus local time.
    offset: f64,
}

#[derive(Debug, Default)]
pub struct ServerClock {
    pending: VecDeque<(u32, f64)>,
    samples: VecDeque<Sample>,
    sent: u32,
    next_ping_ms: f64,
    /// The offset in use, and the local time it was last steered.
    current: Option<(f64, f64)>,
    /// The latest server time seen, for following the 32-bit wrap-around.
    server_ms: Option<f64>,
}

impl ServerClock {
    /// Forget everything, as for a new connection.
    pub fn reset(&mut self) {
        let sent = self.sent;
        *self = Self::default();
        // Answers to earlier pings must not match new ones.
        self.sent = sent - sent % BURST_PINGS + BURST_PINGS;
        self.next_ping_ms = 0.0;
    }

    /// The nonce of a ping to send now, if one is due.
    pub fn ping_due(&mut self, now_ms: f64) -> Option<u32> {
        if now_ms < self.next_ping_ms {
            return None;
        }
        let nonce = CLOCK_NONCE | (self.sent & NONCE_MASK);
        self.sent = self.sent.wrapping_add(1);
        let bursting = self.samples.len() < BURST_PINGS as usize;
        self.next_ping_ms = now_ms
            + if bursting {
                BURST_INTERVAL_MS
            } else {
                INTERVAL_MS
            };
        if self.pending.len() >= MAX_PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back((nonce, now_ms));
        Some(nonce)
    }

    /// Send the next ping as soon as it is asked for.
    pub fn ping_soon(&mut self) {
        self.next_ping_ms = 0.0;
    }

    /// Whether `nonce` belongs to the clock, and so concerns nobody else.
    pub fn owns(nonce: u32) -> bool {
        is_clock_nonce(nonce)
    }

    /// An answer to ping `nonce` arrived at `now_ms`, saying the server's clock
    /// read `server_ms`.
    pub fn answered(&mut self, nonce: u32, server_ms: u32, now_ms: f64) {
        let Some(at) = self.pending.iter().position(|&(n, _)| n == nonce) else {
            return;
        };
        let Some((_, sent_ms)) = self.pending.remove(at) else {
            return;
        };
        let round_trip = (now_ms - sent_ms).max(0.0);
        let server_ms = self.unwrap_ms(server_ms);
        if self.samples.len() >= WINDOW {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            round_trip,
            offset: server_ms + round_trip / 2.0 - now_ms,
        });
    }

    /// The full time for a 32-bit server time near the ones seen before.
    pub fn unwrap_ms(&mut self, server_ms: u32) -> f64 {
        let low = f64::from(server_ms);
        let full = match self.server_ms {
            Some(last) => low + ((last - low) / WRAP).round() * WRAP,
            None => low,
        };
        self.server_ms = Some(full);
        full
    }

    fn best(&self) -> Option<Sample> {
        self.samples
            .iter()
            .copied()
            .min_by(|a, b| a.round_trip.total_cmp(&b.round_trip))
    }

    /// The round trip of the sample the estimate rests on.
    pub fn round_trip_ms(&self) -> Option<f64> {
        self.best().map(|sample| sample.round_trip)
    }

    /// The server's clock at local time `now_ms`, once an answer has arrived. It
    /// advances steadily: small corrections are spread out over time.
    pub fn server_time(&mut self, now_ms: f64) -> Option<f64> {
        let target = self.best()?.offset;
        let offset = match self.current {
            Some((offset, steered_ms)) if (target - offset).abs() < SNAP_MS => {
                let step = SLEW * (now_ms - steered_ms).max(0.0);
                offset + (target - offset).clamp(-step, step)
            }
            _ => target,
        };
        self.current = Some((offset, now_ms));
        Some(now_ms + offset)
    }
}
