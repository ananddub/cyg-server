//! Byte-by-byte binary enum message codec for `cyg-web` (`room.msg.<Variant>(...)`, `room.onEnum`).

use std::cell::RefCell;
use std::rc::Rc;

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

pub(crate) fn encode_variant(tag: u8, fields: &[(String, String)], args: &JsValue) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.push(tag);
    for (name, ty) in fields {
        let v = if args.is_object() {
            js_sys::Reflect::get(args, &name.into()).unwrap_or(JsValue::UNDEFINED)
        } else {
            JsValue::UNDEFINED
        };
        let num = v.as_f64().unwrap_or(0.0);
        match ty.as_str() {
            "i8" => out.push((num as i8) as u8),
            "u8" => out.push(num as u8),
            "bool" => out.push(u8::from(v.as_bool().unwrap_or(false))),
            "i16" => out.extend_from_slice(&(num as i16).to_le_bytes()),
            "u16" => out.extend_from_slice(&(num as u16).to_le_bytes()),
            "i32" => out.extend_from_slice(&(num as i32).to_le_bytes()),
            "u32" => out.extend_from_slice(&(num as u32).to_le_bytes()),
            "i64" => out.extend_from_slice(&(num as i64).to_le_bytes()),
            "u64" => out.extend_from_slice(&(num as u64).to_le_bytes()),
            "f32" => out.extend_from_slice(&(num as f32).to_le_bytes()),
            "f64" => out.extend_from_slice(&num.to_le_bytes()),
            "vec2" => {
                let x = js_sys::Reflect::get(&v, &"x".into()).ok().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                let y = js_sys::Reflect::get(&v, &"y".into()).ok().and_then(|y| y.as_f64()).unwrap_or(0.0) as f32;
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
            "vec3" => {
                let x = js_sys::Reflect::get(&v, &"x".into()).ok().and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                let y = js_sys::Reflect::get(&v, &"y".into()).ok().and_then(|y| y.as_f64()).unwrap_or(0.0) as f32;
                let z = js_sys::Reflect::get(&v, &"z".into()).ok().and_then(|z| z.as_f64()).unwrap_or(0.0) as f32;
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
                out.extend_from_slice(&z.to_le_bytes());
            }
            "string" => {
                let s = v.as_string().unwrap_or_default();
                let b = s.as_bytes();
                let len = b.len().min(u8::MAX as usize);
                out.push(len as u8);
                out.extend_from_slice(&b[..len]);
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn decode_variant(variants: &[EnumVariant], raw: &[u8]) -> Option<JsValue> {
    let (&tag, mut cur) = raw.split_first()?;
    let v = variants.get(tag as usize)?;
    let obj = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&obj, &"type".into(), &JsValue::from_str(&v.name));
    for (name, ty) in &v.fields {
        let js_val = match ty.as_str() {
            "i8" => {
                let val = *cur.first()? as i8;
                cur = &cur[1..];
                JsValue::from(val)
            }
            "u8" => {
                let val = *cur.first()?;
                cur = &cur[1..];
                JsValue::from(val)
            }
            "bool" => {
                let val = *cur.first()? != 0;
                cur = &cur[1..];
                JsValue::from_bool(val)
            }
            "i16" => {
                let val = i16::from_le_bytes(cur.get(..2)?.try_into().ok()?);
                cur = &cur[2..];
                JsValue::from(val)
            }
            "u16" => {
                let val = u16::from_le_bytes(cur.get(..2)?.try_into().ok()?);
                cur = &cur[2..];
                JsValue::from(val)
            }
            "i32" => {
                let val = i32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
                cur = &cur[4..];
                JsValue::from(val)
            }
            "u32" => {
                let val = u32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
                cur = &cur[4..];
                JsValue::from(val)
            }
            "i64" => {
                let val = i64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
                cur = &cur[8..];
                JsValue::from_f64(val as f64)
            }
            "u64" => {
                let val = u64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
                cur = &cur[8..];
                JsValue::from_f64(val as f64)
            }
            "f32" => {
                let val = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
                cur = &cur[4..];
                JsValue::from_f64(if val.is_finite() { f64::from(val) } else { 0.0 })
            }
            "f64" => {
                let val = f64::from_le_bytes(cur.get(..8)?.try_into().ok()?);
                cur = &cur[8..];
                JsValue::from_f64(if val.is_finite() { val } else { 0.0 })
            }
            "vec2" => {
                let x = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
                let y = f32::from_le_bytes(cur.get(4..8)?.try_into().ok()?);
                cur = &cur[8..];
                let vec = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&vec, &"x".into(), &JsValue::from_f64(f64::from(x)));
                let _ = js_sys::Reflect::set(&vec, &"y".into(), &JsValue::from_f64(f64::from(y)));
                vec.into()
            }
            "vec3" => {
                let x = f32::from_le_bytes(cur.get(..4)?.try_into().ok()?);
                let y = f32::from_le_bytes(cur.get(4..8)?.try_into().ok()?);
                let z = f32::from_le_bytes(cur.get(8..12)?.try_into().ok()?);
                cur = &cur[12..];
                let vec = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&vec, &"x".into(), &JsValue::from_f64(f64::from(x)));
                let _ = js_sys::Reflect::set(&vec, &"y".into(), &JsValue::from_f64(f64::from(y)));
                let _ = js_sys::Reflect::set(&vec, &"z".into(), &JsValue::from_f64(f64::from(z)));
                vec.into()
            }
            "string" => {
                let len = *cur.first()? as usize;
                cur = &cur[1..];
                let s = std::str::from_utf8(cur.get(..len)?).ok()?;
                cur = &cur[len..];
                JsValue::from_str(s)
            }
            _ => return None,
        };
        let _ = js_sys::Reflect::set(&obj, &name.into(), &js_val);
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
                let _ = ws.send_with_u8_array(&frame);
            }
        });
        let _ = js_sys::Reflect::set(&obj, &v.name.clone().into(), cb.as_ref());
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
            let has_fname = js_sys::Reflect::has(first, &fname.into()).unwrap_or(false);
            if !has_fname
                && (ftype == "vec2" || ftype == "vec3")
                && (js_sys::Reflect::has(first, &"x".into()).unwrap_or(false)
                    || js_sys::Reflect::has(first, &"y".into()).unwrap_or(false))
            {
                let obj = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&obj, &fname.into(), first);
                return encode_variant(tag, fields, &obj);
            }
        }
        return encode_variant(tag, fields, first);
    }
    let obj = js_sys::Object::new();
    for (i, (fname, _)) in fields.iter().enumerate() {
        if let Some(val) = raw_args.get(i) {
            let _ = js_sys::Reflect::set(&obj, &fname.into(), val);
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
        let _ = js_sys::Reflect::set(&handler, &"apply".into(), apply_cb.as_ref());
        let fn_proxy = js_sys::Proxy::new(&object_ctor, &handler);
        let _ = js_sys::Reflect::set(&obj, &v.name.clone().into(), &fn_proxy);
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
    let _ = js_sys::Reflect::set(&obj, &"decode".into(), decode_cb.as_ref());
    inner.borrow_mut()._closures.push(decode_cb.into_js_value());

    obj.into()
}
