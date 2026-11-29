use engine_sdk::{CygBackend, GameRoom, game_room};

#[derive(CygBackend)]
enum Msg {
    Ping,
}

#[derive(Default)]
struct Room;

#[game_room(backend = Msg)]
impl GameRoom for Room {}

fn main() {}
