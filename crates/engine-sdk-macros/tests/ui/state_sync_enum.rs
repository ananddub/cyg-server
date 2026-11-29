use engine_sdk::StateSync;

#[derive(Clone, Default, PartialEq, StateSync)]
enum BadState {
    #[default]
    Idle,
}

fn main() {}
