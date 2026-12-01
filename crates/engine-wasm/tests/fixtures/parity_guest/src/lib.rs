//! wasm32 guest wrapping the shared `sim` for the native-vs-wasm parity test.
mod sim;
use std::sync::Mutex;

static SIM: Mutex<Option<sim::Sim>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "C" fn sim_init(seed: u64) {
    *SIM.lock().unwrap() = Some(sim::Sim::new(seed));
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_step(kind: u32, a: f32, b: f32) {
    SIM.lock().unwrap().as_mut().unwrap().step(kind, a, b);
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_hash() -> u64 {
    SIM.lock().unwrap().as_ref().unwrap().hash()
}
