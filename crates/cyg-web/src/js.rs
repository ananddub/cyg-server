//! Property access helpers: keys are interned so repeated hot-path lookups reuse one JS string.

use wasm_bindgen::{JsValue, intern};

/// `obj[key]`, `undefined` when missing or inaccessible.
#[inline]
pub(crate) fn get(obj: &JsValue, key: &str) -> JsValue {
    js_sys::Reflect::get(obj, &JsValue::from_str(intern(key))).unwrap_or(JsValue::UNDEFINED)
}

/// `obj[key] = value`; `false` if the assignment was rejected (frozen object, …).
#[inline]
pub(crate) fn set(obj: &JsValue, key: &str, value: &JsValue) -> bool {
    js_sys::Reflect::set(obj, &JsValue::from_str(intern(key)), value).unwrap_or(false)
}

/// `key in obj`.
#[inline]
pub(crate) fn has(obj: &JsValue, key: &str) -> bool {
    js_sys::Reflect::has(obj, &JsValue::from_str(intern(key))).unwrap_or(false)
}

/// `Number(obj[key])`, as `cyg.js` coerces ports: numeric strings count, anything else is `NaN`.
#[inline]
pub(crate) fn number(obj: &JsValue, key: &str) -> f64 {
    let v = get(obj, key);
    v.as_f64()
        .or_else(|| v.as_string().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(f64::NAN)
}
