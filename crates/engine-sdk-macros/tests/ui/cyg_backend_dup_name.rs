use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum Dup {
    Foo,
    #[event("foo")]
    Bar,
}

fn main() {}
