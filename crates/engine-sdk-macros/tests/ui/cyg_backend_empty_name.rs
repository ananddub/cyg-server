use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum Ev {
    #[event("")]
    Empty,
}

fn main() {}
