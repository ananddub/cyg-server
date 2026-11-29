use engine_sdk::game_room;

#[derive(Default)]
struct R;

#[game_room(bogus = 1)]
impl engine_sdk::GameRoom for R {}

fn main() {}
