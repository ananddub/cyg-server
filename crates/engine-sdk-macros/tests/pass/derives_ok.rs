use engine_sdk::{CygBackend, CygInput, CygMessage};

#[derive(CygMessage)]
enum Msg {
    Ping,
    Hit { id: u32, dmg: f32 },
}

#[derive(CygInput)]
enum Input {
    Jump,
    Move { x: f32, y: f32 },
}

#[derive(CygBackend)]
enum Ev {
    #[event("a.b:c-d_e")]
    Custom,
    CamelCase,
}

fn main() {
    let _ = Msg::Ping;
    let _ = Input::Jump;
    let _ = Ev::Custom;
}
