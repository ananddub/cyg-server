//! World snapshots for a world-aware `predictWasm` module: encoding a JS object by the
//! module's `cyg_world_schema` (the same layout as `#[derive(PredictWorld)]`).

use cyg_wire::{Scalar, WriteExt as _};
use wasm_bindgen::prelude::*;

/// Largest snapshot kept with one command (the client core's limit).
pub(crate) const MAX_WORLD_BYTES: usize = cyg_client::MAX_WORLD_BYTES;

/// Append an integer of type `ty`, little-endian, if it is in range.
pub(crate) fn write_int(ty: &str, value: i128, out: &mut Vec<u8>) -> Result<(), String> {
    let scalar = Scalar::from_name(ty).ok_or_else(|| format!("unknown type {ty}"))?;
    if scalar.int_range().is_none() {
        return Err(format!("unknown type {ty}"));
    }
    if out.put_int_checked(scalar, value) {
        Ok(())
    } else {
        Err(format!("{value} is out of range for {ty}"))
    }
}

pub(crate) fn write_float(ty: &str, value: f64, out: &mut Vec<u8>) -> Result<(), String> {
    match Scalar::from_name(ty) {
        Some(s @ (Scalar::F32 | Scalar::F64)) => {
            out.put_scalar(s, value);
            Ok(())
        }
        _ => Err(format!("unknown type {ty}")),
    }
}

pub(crate) fn write_count(count: usize, max: usize, out: &mut Vec<u8>) -> Result<(), String> {
    if count > max {
        return Err(format!("{count} items, at most {max}"));
    }
    out.put_count_u16(count);
    Ok(())
}

fn encode_value(ty: &JsValue, value: &JsValue, out: &mut Vec<u8>, path: &str) -> Result<(), String> {
    if let Some(name) = ty.as_string() {
        return match name.as_str() {
            "f32" | "f64" => {
                let n = value.as_f64().ok_or_else(|| format!("world{path}: expected a number"))?;
                write_float(&name, n, out)
            }
            "bool" => {
                out.push(u8::from(value.is_truthy()));
                Ok(())
            }
            _ => {
                let n: i128 = if value.is_bigint() {
                    i128::from(
                        i64::try_from(value.clone())
                            .ok()
                            .or_else(|| u64::try_from(value.clone()).ok().map(|u| u as i64))
                            .ok_or_else(|| format!("world{path}: integer out of range"))?,
                    )
                } else {
                    let n = value
                        .as_f64()
                        .filter(|n| n.fract() == 0.0)
                        .ok_or_else(|| format!("world{path}: expected {name}"))?;
                    n as i128
                };
                write_int(&name, n, out).map_err(|e| format!("world{path}: {e}"))
            }
        };
    }
    if !value.is_object() {
        return Err(format!("world{path}: expected an object"));
    }
    let item = crate::js::get(ty, "vec");
    if !item.is_undefined() {
        if !js_sys::Array::is_array(value) {
            return Err(format!("world{path}: expected an array"));
        }
        let items = js_sys::Array::from(value);
        let max = crate::js::get(ty, "max").as_f64().unwrap_or(0.0) as usize;
        write_count(items.length() as usize, max, out).map_err(|e| format!("world{path}: {e}"))?;
        for (i, v) in items.iter().enumerate() {
            encode_value(&item, &v, out, &format!("{path}[{i}]"))?;
        }
        return Ok(());
    }
    for field in js_sys::Array::from(&crate::js::get(ty, "fields")).iter() {
        let name = crate::js::get(&field, "name").as_string().unwrap_or_default();
        let key = JsValue::from_str(&name);
        if !js_sys::Reflect::has(value, &key).unwrap_or(false) {
            return Err(format!("world{path}: missing field \"{name}\""));
        }
        encode_value(&crate::js::get(&field, "type"), &crate::js::get(value, &name), out, &format!("{path}.{name}"))?;
    }
    Ok(())
}

/// Bytes as given, or an object encoded by `schema`.
pub(crate) fn encode_world(schema: &JsValue, snapshot: &JsValue) -> Result<Vec<u8>, JsValue> {
    let out = if snapshot.is_instance_of::<js_sys::Uint8Array>() {
        js_sys::Uint8Array::from(snapshot.clone()).to_vec()
    } else {
        if schema.is_undefined() {
            return Err(JsValue::from_str("a world object needs the module's cyg_world_schema"));
        }
        let mut out = Vec::new();
        encode_value(schema, snapshot, &mut out, "").map_err(|e| JsValue::from_str(&e))?;
        out
    };
    if out.len() > MAX_WORLD_BYTES {
        return Err(JsValue::from_str(&format!(
            "a world snapshot is at most {MAX_WORLD_BYTES} bytes"
        )));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_are_little_endian_and_range_checked() {
        let mut out = Vec::new();
        write_int("u16", 0x0102, &mut out).unwrap();
        write_int("i8", -1, &mut out).unwrap();
        write_int("u64", u64::MAX.into(), &mut out).unwrap();
        assert_eq!(out, [2, 1, 255, 255, 255, 255, 255, 255, 255, 255, 255]);
        assert!(write_int("u8", 256, &mut Vec::new()).is_err());
        assert!(write_int("u8", -1, &mut Vec::new()).is_err());
        assert!(write_int("i64", i128::from(i64::MAX) + 1, &mut Vec::new()).is_err());
        assert!(write_int("f32", 1, &mut Vec::new()).is_err());
    }

    #[test]
    fn floats_and_counts() {
        let mut out = Vec::new();
        write_float("f32", 1.5, &mut out).unwrap();
        write_float("f64", -2.0, &mut out).unwrap();
        assert_eq!(&out[..4], &1.5f32.to_le_bytes());
        assert_eq!(&out[4..], &(-2.0f64).to_le_bytes());
        let mut c = Vec::new();
        write_count(3, 4, &mut c).unwrap();
        assert_eq!(c, [3, 0]);
        assert!(write_count(5, 4, &mut Vec::new()).is_err());
    }
}
