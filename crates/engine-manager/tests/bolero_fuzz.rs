//! Bolero fuzzing & property harnesses for `engine-manager` room name validation & registry.

use engine_manager::{MAX_ROOM_NAME_LEN, is_valid_room_name};

#[test]
fn fuzz_is_valid_room_name_enforces_ascii_and_len_bounds() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(name) = std::str::from_utf8(bytes) {
            let ok = is_valid_room_name(name);
            if ok {
                assert!(!name.is_empty());
                assert!(name.len() <= MAX_ROOM_NAME_LEN);
                assert!(name.is_ascii());
            }
        }
    });
}
