use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum Ev {
    #[event(42)]
    Num,
}

fn main() {}
