use engine_sdk::{RoomContext, room};

#[derive(Default)]
struct R;

#[room(manual_sync)]
impl R {
    #[on_create]
    fn a(&mut self, _: &RoomContext) {}
    #[on_create]
    fn b(&mut self, _: &RoomContext) {}
}

fn main() {}
