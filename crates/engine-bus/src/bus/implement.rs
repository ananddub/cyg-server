use smol_str::SmolStr;
use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};
use std::time::Duration;

use crate::{
    bus::{
        channel::{Channel, RingChannel},
        global::*,
        init::Bus,
    },
    init::{
        frames::{FrameKind, OutFrame},
        msg::*,
    },
};

impl Bus {
    pub fn new(input_cap: usize, _delta_cap: usize) -> Arc<Bus> {
        Arc::new(Bus {
            inputs: RingChannel::new(input_cap),
            commands: Channel::new(COMMAND_CAP),
            deltas: Channel::unbounded(),
            kicks: Channel::unbounded(),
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
            webhooks: Channel::new(WEBHOOK_CAP),
            webhook_replies: Channel::new(WEBHOOK_CAP),
            backend_out: Channel::new(BACKEND_CAP),
            backend_in: Channel::new(BACKEND_CAP),
            backend_link: AtomicU8::new(BackendLink::Down as u8),
            backend_in_done: AtomicU64::new(0),
            draining: Default::default(),
        })
    }

    /// Queue an outbound frame, shedding load once the network thread falls far
    /// behind. Returns `false` when the frame was discarded.
    pub fn send_delta(&self, frame: OutFrame) -> bool {
        let queued = self.deltas.tx.len();
        if queued >= DELTA_HARD_LIMIT
            || (queued >= DELTA_SOFT_LIMIT && frame.kind == FrameKind::Unreliable)
        {
            return false;
        }
        self.deltas.tx.try_send(frame).is_ok()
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
