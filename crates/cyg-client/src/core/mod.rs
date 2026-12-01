//! Pure Rust client protocol, schema descriptor, zero-alloc u8-keyed state cache, and timed-sync core.
//!
//! | module | holds |
//! |---|---|
//! | `protocol` | wire constants and the frame header |
//! | `value` | synced values, collections and their encoding |
//! | `event` | events and their queue |
//! | `encode` | outgoing frames |
//! | `decode` | incoming packets and server payloads |
//! | `apply` | state operations |
//! | `query` | reading the synced state |
//! | `connection` | session steps that also touch the state |
//! | `time` | the server's clock and when the state is from |
//! | `smoothing` | interpolated reading of the state |
//! | `command` | numbered player commands and their acknowledgement |
//! | `predict` | predicting the player's own entity |
//! | `reconcile` | state in tick order, and acknowledgements matched to their tick's state |
//! | `transport` | the native connection |

mod apply;
mod command;
mod connection;
mod decode;
mod encode;
mod event;
mod predict;
mod protocol;
mod query;
mod reconcile;
mod reader;
mod smoothing;
mod time;
#[cfg(not(target_arch = "wasm32"))]
mod transport;
mod value;

pub use command::MAX_WORLD_BYTES;
pub use event::{ClientEvent, MAX_EVENTS};
pub use protocol::*;
pub(crate) use value::write_str;
pub use value::{Collection, EntityValue, FieldMeta};

use std::collections::VecDeque;

use engine_webrtc_protocol::{FragmentAssembler, ReliableUdpState};
use rustc_hash::FxHashMap;

use crate::changes::Tracker;
use crate::clock::ServerClock;
use crate::interpolation::Interpolator;
use crate::prediction::{InterpBuffer, PredictionState};
use crate::predicted_events::PredictedEventStore;
use crate::predictor::Predictor;
use crate::session::Session;
use crate::sim_reconciler::SimReconciler;
use crate::spawns::SpawnStore;

pub struct ClientState {
    seq: u16,
    pub(crate) fields: FxHashMap<u8, FieldMeta>,
    pub(crate) entities: FxHashMap<i32, FxHashMap<u8, EntityValue>>,
    pub(crate) collections: FxHashMap<i32, Collection>,
    pub(crate) root: Option<i32>,
    /// Present once the consumer asked for change batches.
    pub(crate) tracker: Option<Box<Tracker>>,
    /// A batch that did not fit the caller's buffer yet.
    pub(crate) unsent_changes: Option<Vec<u8>>,
    events: VecDeque<ClientEvent>,
    dropped_events: u64,
    pub(crate) last_auth_error: Option<(i32, String)>,
    fragments: FragmentAssembler,
    /// Reliable sequence space, acknowledgements and retransmission.
    pub link: ReliableUdpState,
    pub prediction: PredictionState,
    /// Joining, reconnecting and leaving.
    pub session: Session,
    pub(crate) clock: ServerClock,
    /// The local time the application last reported.
    local_ms: f64,
    /// Server tick and time of the newest state received.
    state_time: Option<(u32, f64)>,
    /// Wire `server_ms` of the `OP_TIME` stamp in the packet being applied.
    packet_stamp: Option<u32>,
    /// Tick order of the state and the samples acknowledgements are matched to.
    ticks: reconcile::Ticks,
    /// Past values of the fields the application wants smoothed.
    smooth: Interpolator,
    commands: command::Commands,
    /// The server's ticks a second.
    tick_rate: Option<u16>,
    predictor: Option<Predictor>,
    /// The server values the prediction was last rebuilt from.
    replayed: u32,
    pub interp: InterpBuffer,
    pub(crate) spawns: SpawnStore,
    pub(crate) predicted_events: PredictedEventStore,
    pub(crate) sim_reconciler: SimReconciler,
    sim_replayed: u32,
    #[cfg(not(target_arch = "wasm32"))]
    socket: Option<transport::Socket>,
    #[cfg(not(target_arch = "wasm32"))]
    remote: Option<transport::Remote>,
    /// Certificates trusted for `wss://` besides the public authorities (DER).
    #[cfg(all(not(target_arch = "wasm32"), feature = "tls"))]
    trusted: Vec<Vec<u8>>,
    /// Origin of the session's clock.
    #[cfg(not(target_arch = "wasm32"))]
    epoch: std::time::Instant,
}

impl Default for ClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientState {
    /// The server's ticks a second, once seated: how often to send commands.
    pub fn tick_rate(&self) -> Option<u16> {
        self.tick_rate
    }

    /// The last structured `AuthError` received from the server, if any.
    pub fn last_auth_error(&self) -> Option<(i32, &str)> {
        self.last_auth_error
            .as_ref()
            .map(|(code, msg)| (*code, msg.as_str()))
    }

    /// Take and clear the last structured `AuthError`, if any.
    pub fn take_last_auth_error(&mut self) -> Option<(i32, String)> {
        self.last_auth_error.take()
    }

    pub fn new() -> Self {
        Self {
            seq: 1,
            fields: FxHashMap::default(),
            entities: FxHashMap::default(),
            collections: FxHashMap::default(),
            root: None,
            tracker: None,
            unsent_changes: None,
            events: VecDeque::new(),
            dropped_events: 0,
            last_auth_error: None,
            fragments: FragmentAssembler::new(),
            link: ReliableUdpState::new(),
            prediction: PredictionState::new(),
            session: Session::default(),
            clock: ServerClock::default(),
            local_ms: 0.0,
            state_time: None,
            packet_stamp: None,
            ticks: reconcile::Ticks::default(),
            smooth: Interpolator::default(),
            commands: command::Commands::default(),
            tick_rate: None,
            predictor: None,
            replayed: 0,
            interp: InterpBuffer::default(),
            spawns: SpawnStore::new(),
            predicted_events: PredictedEventStore::new(),
            sim_reconciler: SimReconciler::new(),
            sim_replayed: 0,
            #[cfg(not(target_arch = "wasm32"))]
            socket: None,
            #[cfg(not(target_arch = "wasm32"))]
            remote: None,
            #[cfg(all(not(target_arch = "wasm32"), feature = "tls"))]
            trusted: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            epoch: std::time::Instant::now(),
        }
    }
}
