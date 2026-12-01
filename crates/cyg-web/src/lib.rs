//! `wasm-bindgen` browser & Node Web SDK wrapping `cyg-client`.

mod client;
mod js;
mod link;
mod lobby;
mod msg;
mod room;
mod rules;
mod state;
mod world;

pub use client::{Client, seat_ws_url};
pub use lobby::Lobby;
pub use room::Room;
pub use state::{CollectionView, EntityView, Prediction, RoomState};

/// Local time in milliseconds: monotonic with sub-millisecond resolution
/// (`performance.now()`), anchored to the wall clock once at start-up so values stay
/// comparable between runs. `Date.now()` is integer-ms and can step with the system clock,
/// which made `renderTime` advance in 16/17 ms jumps at 60 Hz.
#[inline]
pub(crate) fn now_ms() -> f64 {
    thread_local! {
        static CLOCK: (Option<js_sys::Function>, js_sys::Object, f64) = init_clock();
    }
    CLOCK.with(|(now, perf, origin)| match now {
        Some(f) => f
            .call0(perf)
            .ok()
            .and_then(|v| v.as_f64())
            .map_or_else(js_sys::Date::now, |t| origin + t),
        None => js_sys::Date::now(),
    })
}

fn init_clock() -> (Option<js_sys::Function>, js_sys::Object, f64) {
    use wasm_bindgen::JsCast;
    let global = js_sys::global();
    let perf = js_sys::Reflect::get(&global, &"performance".into())
        .ok()
        .and_then(|p| p.dyn_into::<js_sys::Object>().ok());
    let now = perf.as_ref().and_then(|p| {
        js_sys::Reflect::get(p, &"now".into())
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
    });
    let perf = perf.unwrap_or_default();
    let origin = match &now {
        Some(f) => f
            .call0(&perf)
            .ok()
            .and_then(|v| v.as_f64())
            .map_or(0.0, |t| js_sys::Date::now() - t),
        None => 0.0,
    };
    (now, perf, origin)
}

/// The local clock `Room` stamps everything with (`serverTime`, `renderTime`, pings): monotonic
/// milliseconds with sub-millisecond resolution. Read it to share the SDK's timebase.
#[wasm_bindgen::prelude::wasm_bindgen(js_name = nowMs)]
pub fn now_ms_js() -> f64 {
    now_ms()
}

#[inline]
pub(crate) fn now_u64() -> u64 {
    now_ms().max(0.0) as u64
}
