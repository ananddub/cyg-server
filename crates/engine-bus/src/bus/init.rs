use std::sync::atomic::AtomicBool;
use crossbeam_utils::CachePadded;

use crate::bus::channel::{Channel, RingChannel};
use crate::init::{
    frames::{InputMsg, OutFrame, SimEvent},
    msg::{
        MapReload, MatchFinished, RoomOwnership, RoomSnapshot, SeatUpdate, SettingsReload,
        SimCommand, SnapshotFetch, StatWrite, VoiceCommand, WasmReload,
    },
};

pub struct Bus {
    pub inputs: RingChannel<InputMsg>,
    pub commands: Channel<SimCommand>,
    pub deltas: Channel<OutFrame>,
    pub voice_cmds: Channel<VoiceCommand>,
    pub reloads: Channel<WasmReload>,
    pub map_reloads: Channel<MapReload>,
    pub settings: Channel<SettingsReload>,
    pub events: RingChannel<SimEvent>,
    pub matches: RingChannel<MatchFinished>,
    pub snapshots: RingChannel<RoomSnapshot>,
    pub fetches: Channel<SnapshotFetch>,
    pub ownership: RingChannel<RoomOwnership>,
    pub seats: RingChannel<SeatUpdate>,
    pub stats: RingChannel<StatWrite>,
    pub draining: CachePadded<AtomicBool>,
}
