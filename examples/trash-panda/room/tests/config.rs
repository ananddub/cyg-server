//! `cyg.toml` parses with the server's own loader and declares the `town` room.

#[test]
fn cyg_toml_declares_the_town_room() {
    let toml = include_str!("../../cyg.toml");
    let cfg = engine_config::parse_config(toml).expect("cyg.toml parses");
    assert_eq!(cfg.tick_rate, 30);
    assert_eq!(cfg.max_clients, 16);
    assert!(cfg.features.rewind);
    let town = cfg.rooms.get("town").expect("[rooms.town]");
    assert_eq!((town.max_clients, town.tick_rate), (Some(16), Some(30)));
    assert!(cfg.wasm_module.ends_with("trash_panda_room.wasm"));
}
