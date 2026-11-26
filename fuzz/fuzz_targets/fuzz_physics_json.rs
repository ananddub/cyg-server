#![no_main]
use libfuzzer_sys::fuzz_target;
use engine_physics::{PhysicsWorld2D, PhysicsWorld3D};

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = PhysicsWorld2D::from_json(s, 1.0 / 60.0);
        let _ = PhysicsWorld3D::from_json(s, 1.0 / 60.0);
    }
});
