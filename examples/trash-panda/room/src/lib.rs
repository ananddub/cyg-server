//! Trash Panda Royale guest room (Rust → `wasm32-unknown-unknown`): the `town` room, a port of the original
//! game's Colyseus server with the shared deterministic step run once per received input frame.
//!
//! * `state`: the synced entities (players, cars, townsfolk and grenades are whole-entity secret; the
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
pub mod ids;
pub mod interest;
pub mod loot;
pub mod model;
pub mod msg;
pub mod peds;
pub mod poles;
pub mod round;
pub mod sewers;
pub mod state;
pub mod traffic;
pub mod world;

use engine_sdk::{Client, Deserialize, GameRoom, RoomContext, game_room};
use trash_panda_sim::consts::TICK_RATE;
use trash_panda_sim::predict::Cmd;

pub use game::TownRoom;
use msg::{ClientMsg, ServerMsg};
use trash_panda_sim::predict::button;

/// What a player sends to join: a name and an outfit.
#[derive(Default, Deserialize)]
#[serde(crate = "engine_sdk::serde")]
pub struct TownOptions {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub look: Option<u32>,
}

/// The sim input and the "shoot from over the back" flag of one wire frame.
pub fn decode_frame(payload: &[u8]) -> Option<(trash_panda_sim::sim::InputLike, bool)> {
    use engine_sdk::CygInput;
    let cmd = Cmd::decode_input(payload)?;
    let Cmd::Frame { buttons, .. } = cmd;
    Some((cmd.to_input(), buttons & button::EYE != 0))
}

impl TownRoom {
    /// A client message (not an input frame).
    pub fn on_message(&mut self, _ctx: &RoomContext, client: Client, msg: ClientMsg) {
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

    /// One wire input frame: decoded, sanitized and buffered for the next step.
    pub fn on_frame(&mut self, sid: i32, number: u32, payload: &[u8]) {
        if let Some((input, eye)) = decode_frame(payload) {
            self.queue_input(sid, number, input, eye);
        }
    }
}

#[game_room(input = Cmd, msg = ClientMsg, server_msg = ServerMsg, max_clients = 16)]
impl GameRoom for TownRoom {
    type Options = TownOptions;

    fn on_create(&mut self, _ctx: &RoomContext) {
        self.create_world();
    }

    fn on_join(&mut self, _ctx: &RoomContext, client: Client, options: TownOptions) {
        if !self.join(client.id(), &options.name, options.look) {
            client.kick();
        }
    }

    fn on_tick(&mut self, _ctx: &RoomContext, _tick: i32, _dt: f32) {
        // (the fixed step: the shared sim integrates at exactly 1 / TICK_RATE)
        self.step(1.0 / TICK_RATE);
    }

    fn on_command(&mut self, _ctx: &RoomContext, client: Client, number: u32, command: &[u8]) {
        self.on_frame(client.id(), number, command);
    }

    fn on_input(&mut self, _ctx: &RoomContext, client: Client, payload: &[u8]) {
        let n = self.players.get(&client.id()).map_or(0, |p| p.last_number.wrapping_add(1));
        self.on_frame(client.id(), n, payload);
    }

    /// The connection was lost: hold the seat for 20 s (the body stays in the round).
    fn on_drop(&mut self, _ctx: &RoomContext, client: Client) {
        self.drop_client(client.id());
    }

    fn on_reconnect(&mut self, _ctx: &RoomContext, client: Client) {
        self.reconnect(client.id());
    }

    fn on_leave(&mut self, _ctx: &RoomContext, client: Client, _consented: bool) {
        self.leave(client.id());
    }
}
