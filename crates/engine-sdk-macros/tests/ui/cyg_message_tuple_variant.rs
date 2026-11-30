use engine_sdk::CygMessage;

#[derive(CygMessage)]
enum Msg {
    Hit(u32),
}

fn main() {}
