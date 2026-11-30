use engine_sdk::CygMessage;

#[derive(CygMessage)]
enum Msg {
    Bad { x: std::collections::HashMap<u32, u32> },
}

fn main() {}
