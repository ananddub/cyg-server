//! Bolero fuzzing & property harnesses for `engine-config` TOML parsing boundaries.

use engine_config::parse_config;

#[test]
fn fuzz_parse_config_arbitrary_toml_never_panics() {
    bolero::check!().for_each(|bytes: &[u8]| {
        if let Ok(toml_str) = std::str::from_utf8(bytes) {
            let _ = parse_config(toml_str);
        }
    });
}
