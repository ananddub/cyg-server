//! The server's clock and when the state is from. Local times are milliseconds
//! from any monotonic clock of the application's choosing.

use smallvec::SmallVec;

use super::ClientState;

impl ClientState {
    /// Report the local time before feeding packets that just arrived.
    pub fn set_time(&mut self, now_ms: f64) {
        self.local_ms = now_ms;
        self.settle_acks(now_ms);
    }

    /// A clock ping to send now, if one is due. Call it often, for instance every
    /// frame; the native transport does this by itself.
    pub fn clock_ping(&mut self, now_ms: f64) -> Option<SmallVec<[u8; 256]>> {
        let nonce = self.clock.ping_due(now_ms)?;
        match self.view_delay_ms() {
            // The server rewinds this much further for lag compensation.
            Some(delay) => Some(self.encode_view_ping(nonce, delay)),
            None => Some(self.encode_ping(nonce)),
        }
    }

    /// The server's clock in milliseconds at local time `now_ms`, once known.
    pub fn server_time(&mut self, now_ms: f64) -> Option<f64> {
        self.clock.server_time(now_ms)
    }

    /// The round trip behind the clock estimate, in milliseconds.
    pub fn clock_round_trip(&self) -> Option<f64> {
        self.clock.round_trip_ms()
    }

    /// Server tick and server time of the newest synced state received.
    pub fn state_time(&self) -> Option<(u32, f64)> {
        self.state_time
    }

    /// Returns the full server time of the stamp.
    pub(super) fn stamp_state(&mut self, tick: u32, server_ms: u32) -> f64 {
        let server_ms = self.clock.unwrap_ms(server_ms);
        // Packets may arrive out of order.
        if self
            .state_time
            .is_none_or(|(_, newest)| server_ms >= newest)
        {
            self.state_time = Some((tick, server_ms));
        }
        server_ms
    }

    /// A new connection may lead to a server with another clock.
    pub(super) fn reset_time(&mut self) {
        self.clock.reset();
        self.state_time = None;
        self.ticks.clear();
        self.smooth.clear();
    }

    /// The application's clock when it last reported it.
    pub(super) fn local_ms(&self) -> f64 {
        self.local_ms
    }
}
