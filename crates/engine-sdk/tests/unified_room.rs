use engine_sdk::{AuthError, Client, RoomContext, game_room};

#[derive(Default)]
struct Unified {
    log: Vec<&'static str>,
}

#[game_room(manual_sync)]
impl Unified {
    #[on_create]
    fn created(&mut self, _ctx: &RoomContext) { self.log.push("create"); }
    #[on_auth]
    fn auth(&mut self, _c: &RoomContext, _cl: Client, _o: &()) -> Result<(), AuthError> {
        self.log.push("auth");
        Ok(())
    }
    #[on_join]
    fn joined(&mut self, _c: &RoomContext, _cl: Client, _o: ()) { self.log.push("join"); }
    #[on_leave]
    fn left(&mut self, _c: &RoomContext, _cl: Client, _consented: bool) { self.log.push("leave"); }
    #[on_step]
    fn step(&mut self, _c: &RoomContext, _t: i32, _dt: f32) { self.log.push("step"); }
    #[on_tick]
    fn tick(&mut self, _c: &RoomContext, _t: i32, _dt: f32) { self.log.push("tick"); }
    #[on_message]
    fn msg(&mut self, _c: &RoomContext, _cl: Client, _t: &str, _p: &[u8]) { self.log.push("msg"); }
}

#[test]
fn unified_hooks_dispatch() {
    on_create();
    assert_eq!(on_auth(1), 1);
    on_join(1);
    on_tick(1, 0.05);
    cyg_predict_step(2, 0.05);
    on_leave(1, 1);
    __cyg_with_room(|r| {
        assert_eq!(r.log, ["create", "auth", "join", "step", "tick", "step", "leave"]);
    });
}
