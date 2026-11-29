use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum Reserved {
    #[event("room.created")]
    Created,
}

fn main() {}
