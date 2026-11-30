//! Parsing of the JS arguments shared with `cyg.js`: field rules and `u64` keys.

use cyg_client::interpolation::{Blend, FieldRule};
use wasm_bindgen::prelude::*;

/// `angle: "degrees" | "radians" | <full turn>` as a blend. `None`/`0`/unknown: linear.
pub(crate) fn blend_for(name: Option<&str>, turn: Option<f64>) -> Blend {
    let turn = match name {
        Some("degrees") => 360.0,
        Some("radians") => std::f64::consts::TAU,
        _ => turn.unwrap_or(0.0),
    };
    if turn.is_finite() && turn > 0.0 {
        Blend::Angle { turn: turn as f32 }
    } else {
        Blend::Linear
    }
}

pub(crate) fn rule_for(angle_name: Option<&str>, angle_turn: Option<f64>, snap: f64) -> FieldRule {
    FieldRule {
        blend: blend_for(angle_name, angle_turn),
        snap: if snap.is_finite() && snap > 0.0 { snap as f32 } else { 0.0 },
    }
}

/// `name | [name, ...] | { name: true | { angle, snap } }`, as `cyg.js`'s `fieldRules`.
pub(crate) fn parse_rules(fields: &JsValue) -> Result<Vec<(String, FieldRule)>, JsValue> {
    if let Some(name) = fields.as_string() {
        return Ok(vec![(name, FieldRule::default())]);
    }
    if js_sys::Array::is_array(fields) {
        let mut out = Vec::new();
        for v in js_sys::Array::from(fields).iter() {
            let name = v
                .as_string()
                .ok_or_else(|| JsValue::from_str("field names must be strings"))?;
            out.push((name, FieldRule::default()));
        }
        return Ok(out);
    }
    if fields.is_object() {
        let mut out = Vec::new();
        for entry in js_sys::Object::entries(fields.unchecked_ref()).iter() {
            let pair = js_sys::Array::from(&entry);
            let name = pair.get(0).as_string().unwrap_or_default();
            let spec = pair.get(1);
            let angle = crate::js::get(&spec, "angle");
            let rule = rule_for(
                angle.as_string().as_deref(),
                angle.as_f64(),
                crate::js::get(&spec, "snap").as_f64().unwrap_or(0.0),
            );
            out.push((name, rule));
        }
        return Ok(out);
    }
    Err(JsValue::from_str("fields must be a name, a list, or an object"))
}

/// A `u64` from a `bigint` or a plain number; `0` when absent.
pub(crate) fn to_u64(v: &JsValue) -> u64 {
    if v.is_bigint() {
        return u64::try_from(v.clone()).unwrap_or(0);
    }
    v.as_f64().filter(|n| n.is_finite() && *n >= 0.0).map_or(0, |n| n as u64)
}

pub(crate) fn opt(obj: &JsValue, key: &str) -> JsValue {
    if obj.is_object() { crate::js::get(obj, key) } else { JsValue::UNDEFINED }
}

pub(crate) fn vec3(v: &JsValue) -> [f32; 3] {
    let mut out = [0.0; 3];
    if js_sys::Array::is_array(v) {
        for (i, x) in js_sys::Array::from(v).iter().take(3).enumerate() {
            out[i] = x.as_f64().unwrap_or(0.0) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_turns() {
        assert_eq!(blend_for(Some("degrees"), None), Blend::Angle { turn: 360.0 });
        assert_eq!(blend_for(Some("radians"), None), Blend::Angle { turn: std::f64::consts::TAU as f32 });
        assert_eq!(blend_for(None, Some(1.0)), Blend::Angle { turn: 1.0 });
        assert_eq!(blend_for(None, None), Blend::Linear);
        assert_eq!(blend_for(None, Some(0.0)), Blend::Linear);
        assert_eq!(blend_for(None, Some(-3.0)), Blend::Linear);
        assert_eq!(blend_for(None, Some(f64::NAN)), Blend::Linear);
        assert_eq!(blend_for(Some("bogus"), None), Blend::Linear);
    }

    #[test]
    fn snap_is_clamped_to_non_negative_finite() {
        assert_eq!(rule_for(None, None, 3.0).snap, 3.0);
        assert_eq!(rule_for(None, None, -1.0).snap, 0.0);
        assert_eq!(rule_for(None, None, f64::INFINITY).snap, 0.0);
        let r = rule_for(Some("radians"), None, 3.0);
        assert!(matches!(r.blend, Blend::Angle { .. }) && r.snap == 3.0);
    }
}
