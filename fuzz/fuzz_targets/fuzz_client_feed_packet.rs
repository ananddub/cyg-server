#![no_main]
use libfuzzer_sys::fuzz_target;
use cyg_client::ClientState;

fuzz_target!(|data: &[u8]| {
    let mut c = ClientState::new();
    c.feed_packet(data);
    while c.pop_event().is_some() {}
});
