use engine_sdk::{Client, CygMessage, RoomContext, room};

#[derive(CygMessage, Debug, PartialEq)]
enum ClientMsg { Ping, Hit { id: u32 } }

#[derive(Default)]
struct Typed { got: Vec<String> }

#[room(msg = ClientMsg, manual_sync)]
impl Typed {
    #[on_message]
    fn on_msg(&mut self, _c: &RoomContext, _cl: Client, m: ClientMsg) {
        self.got.push(format!("{m:?}"));
    }
}

#[test]
fn typed_message_routes_to_hook() {
    __cyg_with_room(|r| {
        r.on_msg(&RoomContext, Client::new(1), ClientMsg::Hit { id: 3 });
        assert_eq!(r.got, ["Hit { id: 3 }"]);
    });
    let _ = ClientMsg::Ping;
}
