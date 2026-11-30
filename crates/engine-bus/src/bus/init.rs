use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64};
use crossbeam_utils::CachePadded;

use crate::bus::channel::{Channel, RingChannel};
use crate::init::{
    frames::{InputMsg, OutFrame, PeerId, SimEvent},
    msg::{
        BackendIn, BackendOut, RoomSnapshot, SimCommand, SnapshotFetch, VoiceCommand,
        WebhookReply, WebhookRequest,
    },
};

pub struct Bus {
    pub inputs: RingChannel<InputMsg>,
    pub commands: Channel<SimCommand>,
    pub deltas: Channel<OutFrame>,
    /// Peers the simulation removed; the network thread must disconnect them.
    pub kicks: Channel<PeerId>,
    pub voice_cmds: Channel<VoiceCommand>,
    pub events: RingChannel<SimEvent>,
    pub snapshots: RingChannel<RoomSnapshot>,
    pub fetches: Channel<SnapshotFetch>,
    pub webhooks: Channel<WebhookRequest>,
    pub webhook_replies: Channel<WebhookReply>,
    pub backend_out: Channel<BackendOut>,
    pub backend_in: Channel<BackendIn>,
    pub backend_link: CachePadded<AtomicU8>,
    pub backend_in_done: CachePadded<AtomicU64>,
    pub draining: CachePadded<AtomicBool>,
}
