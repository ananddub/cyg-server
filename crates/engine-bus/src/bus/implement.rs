use smol_str::SmolStr;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use crate::{
    bus::{
        channel::{Channel, RingChannel},
        global::*,
        init::Bus,
    },
    init::msg::*,
};

impl Bus {
    pub fn new(input_cap: usize, delta_cap: usize) -> Arc<Bus> {
        Arc::new(Bus {
            inputs: RingChannel::new(input_cap),
            commands: Channel::new(COMMAND_CAP),
            deltas: Channel::new(delta_cap),
            voice_cmds: Channel::new(VOICE_CMD_CAP),
            reloads: Channel::new(RELOAD_CAP),
            map_reloads: Channel::new(MAP_RELOAD_CAP),
            settings: Channel::new(SETTINGS_CAP),
            events: RingChannel::new(EVENT_CAP),
            matches: RingChannel::new(MATCH_CAP),
            snapshots: RingChannel::new(SNAPSHOT_CAP),
            fetches: Channel::new(FETCH_CAP),
            ownership: RingChannel::new(OWNERSHIP_CAP),
            seats: RingChannel::new(SEAT_CAP),
            stats: RingChannel::new(STAT_CAP),
            draining: Default::default(),
        })
    }

    pub fn request_drain(&self) {
        self.draining.store(true, Ordering::Relaxed);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Relaxed)
    }

    pub fn fetch_snapshot(&self, room: &str, wait: Duration) -> Option<RoomSnapshot> {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .fetches
            .tx
            .try_send(SnapshotFetch {
                room: SmolStr::from(room),
                reply: reply_tx,
            })
            .is_err()
        {
            return None;
        }
        reply_rx.recv_timeout(wait).ok().flatten()
    }
}
