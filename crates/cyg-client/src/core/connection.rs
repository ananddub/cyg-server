//! Session steps that also touch the synced state: each reconnection attempt
//! receives the state again.

use super::ClientState;

impl ClientState {
    /// [`crate::session::Session::tick`], discarding the old state if an attempt
    /// starts.
    pub fn session_tick(&mut self, now: u64) {
        if self.session.tick(now) {
            self.begin_resync();
        }
    }

    /// [`crate::session::Session::reconnect`], discarding the old state if an
    /// attempt starts.
    pub fn session_reconnect(&mut self, now: u64) -> bool {
        let started = self.session.reconnect(now);
        if started {
            self.begin_resync();
        }
        started
    }
}
