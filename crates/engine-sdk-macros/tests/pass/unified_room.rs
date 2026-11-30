use engine_sdk::{AuthError, Client, RoomContext, room};

#[derive(Default)]
struct R;

#[room(manual_sync)]
impl R {
    #[on_create]
    fn c(&mut self, _: &RoomContext) {}
    #[on_auth]
    fn a(&mut self, _: &RoomContext, _: Client, _: &()) -> Result<(), AuthError> { Ok(()) }
    #[on_join]
    fn j(&mut self, _: &RoomContext, _: Client, _: ()) {}
    #[on_leave]
    fn l(&mut self, _: &RoomContext, _: Client, _: bool) {}
    #[on_step]
    fn s(&mut self, _: &RoomContext, _: i32, _: f32) {}
    #[on_tick]
    fn t(&mut self, _: &RoomContext, _: i32, _: f32) {}
    #[on_message]
    fn m(&mut self, _: &RoomContext, _: Client, _: &str, _: &[u8]) {}
}

fn main() {}
