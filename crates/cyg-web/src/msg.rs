//! Byte-by-byte binary enum message codec for `cyg-web` (`room.msg.<Variant>(...)`, `room.onEnum`).

use std::cell::RefCell;
use std::rc::Rc;

use cyg_wire::{Reader, Scalar, WriteExt as _};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::room::RoomInner;

#[derive(Clone)]
pub(crate) struct EnumVariant {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

pub(crate) fn parse_schema(json: &str) -> Option<Vec<EnumVariant>> {
    let val = js_sys::JSON::parse(json).ok()?;
    let arr: js_sys::Array = val.dyn_into().ok()?;
    let mut variants = Vec::with_capacity(arr.length() as usize);
    for item in arr.iter() {
        let pair: js_sys::Array = item.dyn_into().ok()?;
        let name = pair.get(0).as_string()?;
        let fields_arr: js_sys::Array = pair.get(1).dyn_into().ok()?;
        let mut fields = Vec::with_capacity(fields_arr.length() as usize);
        for f in fields_arr.iter() {
            let fpair: js_sys::Array = f.dyn_into().ok()?;
            let fname = fpair.get(0).as_string()?;
            let ftype = fpair.get(1).as_string()?;
            fields.push((fname, ftype));
        }
        variants.push(EnumVariant { name, fields });
    }
    Some(variants)
}

fn num_of(v: &JsValue, key: &str) -> f32 {
    crate::js::get(v, key).as_f64()
        .unwrap_or(0.0) as f32
}

/// One field as `#[derive(CygMessage)]` writes it: scalars little-endian, `string` as
/// a `u8` length and bytes, `vec:T` as a `u16` count (capped at 65535) then each `T`.
pub(crate) fn encode_field(ty: &str, v: &JsValue, out: &mut Vec<u8>) {
    if let Some(inner) = ty.strip_prefix("vec:") {
        let list = if v.is_object() {
            js_sys::Array::from(v)
        } else {
            js_sys::Array::new()
        };
        let count = out.put_count_u16(list.length() as usize);
        for item in list.iter().take(count) {
            encode_field(inner, &item, out);
        }
        return;
    }
    match ty {
        "bool" => out.put_bool(v.as_bool().unwrap_or(false)),
        "vec2" => out.put_vec2(num_of(v, "x"), num_of(v, "y")),
        "vec3" => out.put_vec3(num_of(v, "x"), num_of(v, "y"), num_of(v, "z")),
        "string" => out.put_str_u8(&v.as_string().unwrap_or_default()),
        // A `bigint` is exact; a plain number is accepted too (exact up to 2^53).
        "i64" if v.is_bigint() => out.put_num(i64::try_from(v.clone()).unwrap_or(0)),
        "u64" if v.is_bigint() => out.put_num(u64::try_from(v.clone()).unwrap_or(0)),
        _ => {
            if let Some(scalar) = Scalar::from_name(ty) {
                out.put_scalar(scalar, v.as_f64().unwrap_or(0.0));
            }
        }
    }
}

pub(crate) fn encode_variant(tag: u8, fields: &[(String, String)], args: &JsValue) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.push(tag);
    for (name, ty) in fields {
        let v = if args.is_object() {
            crate::js::get(args, name)
        } else {
            JsValue::UNDEFINED
        };
        encode_field(ty, &v, &mut out);
    }
    out
}

fn vec_obj(parts: &[(&str, f32)]) -> JsValue {
    let vec = js_sys::Object::new();
    for (k, x) in parts {
        let _ = crate::js::set(&vec, *k, &JsValue::from_f64(f64::from(*x)));
    }
    vec.into()
}

fn finite(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// Bytes one element of type `ty` takes at least (for count sanity checks).
fn min_size(ty: &str) -> usize {
    match ty {
        "vec2" => 8,
        "vec3" => 12,
        _ => Scalar::from_name(ty).map_or(1, Scalar::size),
    }
}

/// One field of type `ty` from `r`; `None` if truncated or malformed.
pub(crate) fn decode_field(ty: &str, r: &mut Reader<'_>) -> Option<JsValue> {
    if let Some(inner) = ty.strip_prefix("vec:") {
        let count = r.u16()? as usize;
        // A count the remaining bytes cannot hold is malformed (and allocates nothing).
        if count.checked_mul(min_size(inner))? > r.remaining() {
            return None;
        }
        let list = js_sys::Array::new();
        for _ in 0..count {
            list.push(&decode_field(inner, r)?);
        }
        return Some(list.into());
    }
    let f = |n: f32| finite(f64::from(n)) as f32;
    Some(match ty {
        "bool" => JsValue::from_bool(r.bool()?),
        "vec2" => vec_obj(&[("x", f(r.f32()?)), ("y", f(r.f32()?))]),
        "vec3" => vec_obj(&[("x", f(r.f32()?)), ("y", f(r.f32()?)), ("z", f(r.f32()?))]),
        "string" => JsValue::from_str(r.str_u8()?),
        // 64-bit integers are `bigint`s: a JS number is exact only up to 2^53.
        "i64" => JsValue::from(r.i64()?),
        "u64" => JsValue::from(r.u64()?),
        _ => {
            let scalar = Scalar::from_name(ty)?;
            let n = scalar.read_f64(r)?;
            // Floats are sanitised; the other integers pass through.
            JsValue::from_f64(if scalar.is_float() { finite(n) } else { n })
        }
    })
}

/// `JSON.parse` of a server event whose variant `kind` has `i64` / `u64` fields: those come back as
/// `bigint`, exact beyond 2^53. The digits are read from the source text (`JSON.parse`'s reviver
/// `context.source`, Chrome 114+, Node 21+, Firefox 135+, Safari 18.4+); an engine without it gets the
/// parsed number, rounded, but still a `bigint`. Falls back to a plain parse when the schema is unknown.
pub(crate) fn parse_event_json(text: &str, schema: &[EnumVariant], kind: &str) -> Result<JsValue, JsValue> {
    let wide = js_sys::Array::new();
    if let Some(variant) = schema.iter().find(|v| v.name == kind) {
        for (name, ty) in &variant.fields {
            if ty == "i64" || ty == "u64" {
                wide.push(&JsValue::from_str(name));
            }
        }
    }
    if wide.length() == 0 {
        return js_sys::JSON::parse(text);
    }
    let parse = js_sys::Function::new_with_args(
        "text, wide",
        "const w = new Set(wide);\
         const revive = (k, v, c) => {\
           if (!w.has(k) || typeof v !== 'number') return v;\
           const s = c && c.source;\
           return typeof s === 'string' && /^-?\\d+$/.test(s) ? BigInt(s) : BigInt(Math.trunc(v));\
         };\
         return JSON.parse(text, revive);",
    );
    parse.call2(&JsValue::NULL, &JsValue::from_str(text), &wide)
}

pub(crate) fn decode_variant(variants: &[EnumVariant], raw: &[u8]) -> Option<JsValue> {
    let (&tag, body) = raw.split_first()?;
    let mut cur = Reader::new(body);
    let v = variants.get(tag as usize)?;
    let obj = js_sys::Object::new();
    let _ = crate::js::set(&obj, "type", &JsValue::from_str(&v.name));
    for (name, ty) in &v.fields {
        let js_val = decode_field(ty, &mut cur)?;
        let _ = crate::js::set(&obj, name, &js_val);
    }
    Some(obj.into())
}

pub(crate) fn build_msg_object(inner: &Rc<RefCell<RoomInner>>) -> JsValue {
    let variants = inner.borrow().msg_schema.clone();
    let obj = js_sys::Object::new();
    for (idx, v) in variants.iter().enumerate() {
        let tag = idx as u8;
        let fields = v.fields.clone();
        let weak = Rc::downgrade(inner);
        let cb = Closure::<dyn FnMut(JsValue)>::new(move |args: JsValue| {
            let Some(cell) = weak.upgrade() else {
                return;
            };
            let bytes = encode_variant(tag, &fields, &args);
            let mut b = cell.borrow_mut();
            let frame = b.core.encode_message("__bin", &bytes);
            if !b.core.session.hold(&frame)
                && let Some(ws) = &b.ws
            {
                ws.send(&frame);
            }
        });
        let _ = crate::js::set(&obj, &v.name, cb.as_ref());
        inner.borrow_mut()._closures.push(cb.into_js_value());
    }
    obj.into()
}

pub(crate) fn encode_variant_args(
    tag: u8,
    fields: &[(String, String)],
    raw_args: &[JsValue],
) -> Vec<u8> {
    if raw_args.is_empty() {
        return encode_variant(tag, fields, &JsValue::UNDEFINED);
    }
    if raw_args.len() == 1 && raw_args[0].is_object() && !js_sys::Array::is_array(&raw_args[0]) {
        let first = &raw_args[0];
        if fields.len() == 1 {
            let (fname, ftype) = &fields[0];
            let has_fname = crate::js::has(first, fname);
            if !has_fname
                && (ftype == "vec2" || ftype == "vec3")
                && (crate::js::has(first, "x")
                    || crate::js::has(first, "y"))
            {
                let obj = js_sys::Object::new();
                let _ = crate::js::set(&obj, fname, first);
                return encode_variant(tag, fields, &obj);
            }
        }
        return encode_variant(tag, fields, first);
    }
    let obj = js_sys::Object::new();
    for (i, (fname, _)) in fields.iter().enumerate() {
        if let Some(val) = raw_args.get(i) {
            let _ = crate::js::set(&obj, fname, val);
        }
    }
    encode_variant(tag, fields, &obj)
}

pub(crate) fn build_input_object(inner: &Rc<RefCell<RoomInner>>) -> JsValue {
    let variants = inner.borrow().input_schema.clone();
    let obj = js_sys::Object::new();
    let object_ctor = js_sys::Reflect::get(&js_sys::global(), &"Object".into())
        .unwrap_or_else(|_| js_sys::Object::new().into());

    for (idx, v) in variants.iter().enumerate() {
        let tag = idx as u8;
        let fields = v.fields.clone();
        let apply_cb = Closure::<dyn FnMut(JsValue, JsValue, js_sys::Array) -> JsValue>::new(
            move |_target: JsValue, _this_arg: JsValue, args: js_sys::Array| {
                let vec: Vec<JsValue> = args.iter().collect();
                let bytes = encode_variant_args(tag, &fields, &vec);
                js_sys::Uint8Array::from(bytes.as_slice()).into()
            },
        );
        let handler = js_sys::Object::new();
        let _ = crate::js::set(&handler, "apply", apply_cb.as_ref());
        let fn_proxy = js_sys::Proxy::new(&object_ctor, &handler);
        let _ = crate::js::set(&obj, &v.name, &fn_proxy);
        inner.borrow_mut()._closures.push(apply_cb.into_js_value());
    }

    let weak = Rc::downgrade(inner);
    let decode_cb = Closure::<dyn FnMut(JsValue) -> JsValue>::new(move |raw: JsValue| {
        let Some(cell) = weak.upgrade() else {
            return JsValue::NULL;
        };
        let bytes = js_sys::Uint8Array::new(&raw).to_vec();
        let variants = &cell.borrow().input_schema;
        decode_variant(variants, &bytes).unwrap_or(JsValue::NULL)
    });
    let _ = crate::js::set(&obj, "decode", decode_cb.as_ref());
    inner.borrow_mut()._closures.push(decode_cb.into_js_value());

    obj.into()
}
