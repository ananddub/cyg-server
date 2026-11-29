use engine_sdk::StateSync;

#[derive(Clone, Default, PartialEq, StateSync)]
struct BadAttr {
    #[sync(bogus)]
    hp: i32,
}

fn main() {}
