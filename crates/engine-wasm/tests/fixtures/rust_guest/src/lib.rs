//! Rust game room fixture used by `engine-wasm` and full-stack Phase 0 E2E tests.

use engine_sdk::{
    AuthError, AutoSync, Client, CygBackend, CygInput, CygMessage, Deserialize, GameRoom, HitShape,
    Impact, MapTracker, Quat, RoomContext, StateSync, StateView, Vec3, game_room,
};

#[derive(CygMessage)]
pub enum GameEvent {
    Moved { id: i32, x: f32 },
    Paused,
}

#[derive(CygMessage)]
pub enum RoomMsg {
    Damage { amount: i32 },
    Emote { text: String },
    Ready,
    /// Lists on the wire (`u16` count + elements): the server answers reversed.
    Roster { ids: Vec<i32>, names: Vec<String> },
}

#[derive(Debug, PartialEq, CygInput)]
pub enum Input {
    Move { dx: f32, dy: f32 },
    Jump,
    Shoot { target: i32 },
}

#[derive(CygBackend)]
pub enum BackendCmd {
    BanPlayer { player_id: i32, reason: String },
    #[event("config.reload")]
    Reload,
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
pub struct Hero {
    pub hp: i32,
    #[sync(unreliable)]
    pub x: f32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default, StateSync)]
#[sync(view_entity)]
pub struct SecretCard {
    pub card_val: i32,
    #[sync(unreliable)]
    pub card_x: f32,
    #[sync(view)]
    pub card_hand: i32,
}

#[derive(Default, Deserialize)]
#[serde(crate = "engine_sdk::serde")]
struct JoinData {
    #[serde(default)]
    name: String,
}

#[derive(Default, AutoSync)]
struct Room {
    #[sync]
    heroes: MapTracker<Hero>,
    #[sync]
    secrets: MapTracker<SecretCard>,
    #[view]
    view: StateView,
}

impl Room {
    fn on_backend(&mut self, ctx: &RoomContext, cmd: BackendCmd) {
        match cmd {
            BackendCmd::BanPlayer { player_id, reason } => {
                ctx.kick(player_id);
                let _ = ctx.backend().emit_raw("ban_ack", &format!("{{\"reason\":\"{reason}\"}}"));
            }
            BackendCmd::Reload => {
                ctx.net().broadcast(b"reloaded");
            }
        }
    }

    fn on_message(&mut self, ctx: &RoomContext, client: Client, msg: RoomMsg) {
        match msg {
            RoomMsg::Damage { amount } => {
                if let Some(hero) = self.heroes.get_mut(client.id()) {
                    hero.hp -= amount;
                }
                client.send(&RoomMsg::Damage { amount });
            }
            RoomMsg::Emote { text } => {
                ctx.net().broadcast_bin(&RoomMsg::Emote { text });
            }
            RoomMsg::Ready => {
                client.send(&RoomMsg::Ready);
            }
            RoomMsg::Roster { mut ids, mut names } => {
                ids.reverse();
                names.reverse();
                client.send(&RoomMsg::Roster { ids, names });
            }
        }
    }
}

#[game_room(msg = RoomMsg, input = Input, backend = BackendCmd)]
impl GameRoom for Room {
    type Options = JoinData;

    fn on_auth(
        &mut self,
        _ctx: &RoomContext,
        _client: Client,
        options: &JoinData,
    ) -> Result<(), AuthError> {
        if options.name == "forbidden" {
            return Err(AuthError::new("forbidden name"));
        }
        if options.name == "banned" {
            return Err(AuthError::with_code(4003, "level too low"));
        }
        Ok(())
    }

    fn on_join(&mut self, _ctx: &RoomContext, client: Client, options: JoinData) {
        let name = if options.name.is_empty() {
            client.auth("sub").unwrap_or_else(|| format!("p{}", client.id()))
        } else {
            options.name
        };
        self.heroes.insert(
            client.id(),
            Hero {
                hp: 100,
                x: 0.0,
                name,
            },
        );
    }

    fn on_message(&mut self, ctx: &RoomContext, client: Client, msg_type: &str, payload: &[u8]) {
        match msg_type {
            "hit" => {
                if let Some(hero) = self.heroes.get_mut(client.id()) {
                    hero.hp -= 10;
                }
            }
            "move" => {
                if let Some(hero) = self.heroes.get_mut(client.id()) {
                    hero.x += 5.0;
                }
            }
            "ping" => client.send_raw("pong", payload),
            "bcast_except" => {
                ctx.broadcast_except(client, &GameEvent::Moved { id: client.id(), x: 999.0 });
            }
            "start_timer" => {
                ctx.clock().after(10.0);
            }
            "secret_spawn" => {
                let id = 9000 + client.id();
                self.secrets.insert(
                    id,
                    SecretCard {
                        card_val: 777,
                        card_x: 123.5,
                        card_hand: 99,
                    },
                );
                // A `StateView` is keyed by wire id (`block * ENTITY_SPAN + id`), not by map key.
                let wire = self.secrets.wire_id(id);
                self.view.show(client, wire);
                self.view.allow(client, wire);
            }
            "secret_hide" => {
                self.view.hide(client, self.secrets.wire_id(9001));
            }
            "secret_show" => {
                self.view.show(client, self.secrets.wire_id(9001));
            }
            "secret_move" => {
                if let Some(c) = self.secrets.get_mut(9001) {
                    c.card_val = 888;
                    c.card_x = 456.25;
                }
            }
            _ => {}
        }
    }

    fn on_timer(&mut self, ctx: &RoomContext, _timer: engine_sdk::TimerId) {
        ctx.broadcast(&GameEvent::Paused);
    }

    fn on_command(&mut self, ctx: &RoomContext, client: Client, number: u32, command: &[u8]) {
        if command == b"step" {
            if let Some(hero) = self.heroes.get_mut(client.id()) {
                hero.x = number as f32;
            }
        } else if let Some(input) = Input::decode_input(command) {
            if let Input::Move { dx, .. } = input
                && let Some(hero) = self.heroes.get_mut(client.id())
            {
                hero.x += dx;
                let x = hero.x;
                ctx.emit(&GameEvent::Moved { id: client.id(), x });
            }
        } else {
            self.on_input(ctx, client, command);
        }
    }

    fn on_webhook(&mut self, ctx: &RoomContext, request_id: i32, status: i32, body: &[u8]) {
        let mut out = vec![request_id as u8, status as u8];
        out.extend_from_slice(body);
        ctx.net().broadcast(&out);
    }

    fn on_backend_event(&mut self, ctx: &RoomContext, event: &str, data: &[u8]) {
        let mut out = Vec::with_capacity(event.len() + 1 + data.len());
        out.extend_from_slice(event.as_bytes());
        out.push(b':');
        out.extend_from_slice(data);
        ctx.net().broadcast(&out);
    }

    fn on_drop(&mut self, _ctx: &RoomContext, client: Client) {
        client.allow_reconnection(15);
    }

    fn on_leave(&mut self, _ctx: &RoomContext, client: Client, _consented: bool) {
        self.heroes.remove(client.id());
        self.view.remove_client(client);
    }

    fn on_input(&mut self, ctx: &RoomContext, _client: Client, payload: &[u8]) {
        if payload == b"range" {
            ctx.net().broadcast(range(ctx).as_bytes());
            return;
        }
        ctx.net().broadcast(payload);
        // Exercises the random import.
        let _ = ctx.rand();
    }
}

/// Two balls either side of the origin, a wall before the left one, and what
/// rays, a ball and blasts meet, written out as text.
fn range(ctx: &RoomContext) -> String {
    for (id, x) in [(10, 5.0), (11, -3.0)] {
        ctx.rewind_record(id, Vec3::new(x, 0.0, 0.0));
        let ball = HitShape::Sphere {
            center: Vec3::ZERO,
            radius: 1.0,
        };
        ctx.add_hitbox(id, 7, ball);
    }
    let wall = HitShape::Box {
        center: Vec3::new(-1.5, 0.0, 0.0),
        half: Vec3::new(0.1, 2.0, 2.0),
    };
    ctx.add_wall(wall, Quat::IDENTITY);

    let met = |x: f32, radius: f32| match ctx.rewind_sweep(0, Vec3::ZERO, Vec3::new(x, 0.0, 0.0), 100.0, radius, -1)
    {
        Some(Impact::Entity(hit)) => format!("{}:{}@{:.1}", hit.entity_id, hit.part, hit.distance),
        Some(Impact::Wall { distance, point }) => format!("wall@{distance:.1}/{:.1}", point.x),
        None => "nothing".into(),
    };
    let blast = |shield: bool| {
        ctx.rewind_blast(0, Vec3::ZERO, 10.0, -1, shield)
            .iter()
            .map(|hit| format!("{}@{:.1}", hit.entity_id, hit.distance))
            .collect::<Vec<_>>()
            .join(",")
    };
    let before = [met(1.0, 0.0), met(1.0, 0.5), met(-1.0, 0.0), blast(true), blast(false)];
    let ray = ctx.rewind_raycast(0, Vec3::ZERO, Vec3::NEG_X, 100.0, -1);
    ctx.clear_walls();
    format!("{} ray={} cleared={}", before.join(" "), ray.is_some(), met(-1.0, 0.0))
}
