use engine_sdk::CygBackend;

#[derive(CygBackend)]
enum TupleTwo {
    Pair(u32, u32),
}

fn main() {}
