use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum BadChars {
    #[event("bad event!")]
    Bad,
}

fn main() {}
