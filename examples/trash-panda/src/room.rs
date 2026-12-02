//! Trash Panda Royale guest room (Rust → `wasm32-unknown-unknown`): the `town` room, a port of the original
//! game's Colyseus server with the shared deterministic step run once per received input frame.
//!
//! * `crate::state`: the synced entities (players, cars, townsfolk and grenades are whole-entity secret; the
//!   round, roster, loot, lids, posts and manholes go to everyone), `msg`: the wire messages.
//! * `round`, `combat`, `traffic`, `peds`, `bins`, `sewers`, `poles`, `loot`, `gulls`, `garbage`,
//!   `interest`: the systems, each an `impl TownRoom` block over the room state in `game`.
//! * `host`: the room's window on the host (clock, messages, reconnection, lag-compensation rewind), with a
//!   recording `MockHost` so everything runs natively in tests.

pub mod bins;
pub mod combat;
pub mod dev;
pub mod game;
pub mod garbage;
pub mod gulls;
pub mod host;
pub mod interest;
pub mod loot;
pub mod msg;
pub mod peds;
pub mod poles;
pub mod round;
pub mod sewers;
pub mod traffic;
pub mod world;

use engine_sdk::{self as cyg, Client, CygOptions, Deserialize};
use crate::sim::consts::TICK_RATE;
use crate::sim::predict::{Cmd, World, predict_step_fn};
use crate::sim::step::PlayerMotion;

pub use game::TownRoom;
use msg::ClientMsg;
use crate::sim::predict::button;

/// What a player sends to join: a name and an outfit.
#[derive(Default, Deserialize, CygOptions)]
#[serde(crate = "engine_sdk::serde")]
pub struct TownOptions {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub look: Option<u32>,
}

#[cyg::room(max_clients = 16)]
impl TownRoom {
    /// The browser's prediction export (`cyg_predict_step*`): the very `step_player` the room runs per
    /// input frame. It reaches no host import, which `cyg build` verifies. `events` exports
    /// `cyg_predict_events_*`: what the newest step set off (`sim::predict::events_bytes`), a lamp post
    /// knocked over or a townsperson run over, which the browser reads right after stepping a frame by hand.
    #[predict(events = crate::sim::predict::events_bytes)]
    fn predict_player(player: &mut PlayerMotion, cmd: &Cmd, world: &World) {
        predict_step_fn(player, cmd, world);
    }

    /// A client message (not an input frame).
    #[on_message]
    pub fn on_message(&mut self, client: Client, msg: ClientMsg) {
        let sid = client.id();
        if !self.players.contains_key(&sid) {
            return;
        }
        match msg {
            ClientMsg::Honk => self.honk(sid),
            ClientMsg::Spectate { target } => self.spectate(sid, target),
            ClientMsg::Gull { on } => self.gull_toggle_msg(sid, on),
            ClientMsg::Taunt => self.taunt(sid),
            #[cfg(feature = "dev")]
            ClientMsg::DbgTp { x, z, y, yaw, with_yaw } => self.dbg_tp(sid, f64::from(x), f64::from(z), Some(f64::from(y)), with_yaw.then_some(f64::from(yaw))),
            #[cfg(feature = "dev")]
            ClientMsg::DbgRide { slot, u } => self.dbg_ride(sid, slot, f64::from(u)),
            #[cfg(feature = "dev")]
            ClientMsg::DbgZoomies { s } => self.dbg_zoomies(sid, f64::from(s)),
            #[cfg(feature = "dev")]
            ClientMsg::DbgHp { hp } => self.dbg_hp(sid, hp),
            #[cfg(feature = "dev")]
            ClientMsg::DbgAmmo { w, n } => self.dbg_ammo(sid, w, n),
            #[cfg(feature = "dev")]
            ClientMsg::DbgGarbage => self.garbage_start_now(),
            #[cfg(feature = "dev")]
            ClientMsg::DbgKo => self.dbg_ko(sid),
            #[cfg(feature = "dev")]
            ClientMsg::DbgGull => self.dbg_gull(sid),
            #[cfg(feature = "dev")]
            ClientMsg::DbgSewer { i } => self.dbg_sewer(sid, i),
            #[cfg(feature = "dev")]
            ClientMsg::DbgRound { phase, skip } => self.dbg_round(phase, f64::from(skip)),
        }
    }

    /// The player step: one typed input frame (decoded by the `#[cyg::room]` macro through `CygInput`),
    /// sanitized and buffered; the shared sim runs it on the next `#[on_tick]`.
    #[on_step]
    pub fn step_input(&mut self, client: Client, number: u32, cmd: &Cmd) {
        let Cmd::Frame { buttons, .. } = *cmd;
        self.queue_input(client.id(), number, cmd.to_input(), buttons & button::EYE != 0);
    }

    #[on_create]
    fn create(&mut self) {
        self.create_world();
    }

    #[on_join]
    fn joined(&mut self, client: Client, options: TownOptions) {
        if !self.join(client.id(), &options.name, options.look) {
            client.kick();
        }
    }

    /// The fixed step: the shared sim integrates at exactly 1 / TICK_RATE (the room step is not
    /// `#[on_step]`: it calls the host for the clock, messages and rewind, so only the typed
    /// `#[predict]` step above is exported to the browser).
    #[on_tick]
    fn tick(&mut self) {
        self.step(1.0 / TICK_RATE);
    }

    /// The connection was lost: hold the seat for 20 s (the body stays in the round).
    #[on_drop]
    fn dropped(&mut self, client: Client) {
        self.drop_client(client.id());
    }

    #[on_reconnect]
    fn reconnected(&mut self, client: Client) {
        self.reconnect(client.id());
    }

    #[on_leave]
    fn left(&mut self, client: Client) {
        self.leave(client.id());
    }
}
