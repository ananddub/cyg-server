use engine_sdk::game_room;

#[derive(Default)]
struct R;

#[game_room(manual_sync = true)]
impl engine_sdk::GameRoom for R {}

fn main() {}
