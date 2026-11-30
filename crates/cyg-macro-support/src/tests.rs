use proc_macro2::TokenStream;
use quote::quote;

use serde_json::{Value, json};

use super::schema::*;
use super::*;

fn class(ty: TokenStream) -> Result<WireTy, String> {
    WireTy::classify(&ty, "X")
}

#[test]
fn classifies_every_wire_type() {
    for s in Scalar::ALL {
        let ty: TokenStream = s.name().parse().unwrap();
        assert_eq!(class(ty), Ok(WireTy::Num(s)));
    }
    assert_eq!(class(quote! { Vec2 }), Ok(WireTy::Vec2));
    assert_eq!(class(quote! { glam::Vec3 }), Ok(WireTy::Vec3));
    assert_eq!(class(quote! { ::glam::Vec3 }), Ok(WireTy::Vec3));
    assert_eq!(class(quote! { String }), Ok(WireTy::Str));
    assert_eq!(class(quote! { std::string::String }), Ok(WireTy::Str));
    assert_eq!(class(quote! { Vec<f32> }), Ok(WireTy::Vec(Box::new(WireTy::Num(Scalar::F32)))));
    assert_eq!(class(quote! { std::vec::Vec<u8> }).unwrap().tag(), "vec:u8");
}

#[test]
fn rejects_unsupported() {
    assert_eq!(class(quote! { usize }).unwrap_err(), "X does not support field type `usize`");
    assert!(class(quote! { Vec<Vec<u8>> }).is_err());
    assert!(class(quote! { Vec<Foo> }).unwrap_err().contains("`Foo`"));
}

#[test]
fn tags_and_ts() {
    assert_eq!(class(quote! { Vec<Vec2> }).unwrap().tag(), "vec:vec2");
    assert_eq!(ts_type(&quote! { Vec<u8> }), "number[]");
    assert_eq!(ts_type(&quote! { Vec<Vec2> }), "({ x: number; y: number })[]");
    assert_eq!(ts_type(&quote! { usize }), "number");
    assert_eq!(ts_type(&quote! { bool }), "boolean");
    assert_eq!(ts_type(&quote! { Foo }), "unknown");
}

#[test]
fn json_is_escaped_and_parses() {
    let v = vec![Variant {
        name: "A\"\\\n".into(),
        fields: vec![("x".into(), "i32".into()), ("t".into(), "vec:string".into())],
    }];
    let s = variants_schema(&v);
    let parsed: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(parsed[0][0], "A\"\\\n");
    assert_eq!(parsed[0][1][1][1], "vec:string");
    assert_eq!(
        variants_schema(&[Variant { name: "U".into(), fields: vec![] }]),
        r#"[["U",[]]]"#
    );
}

#[test]
fn ts_union_shape() {
    let v = vec![
        Variant { name: "Stop".into(), fields: vec![] },
        Variant { name: "Move".into(), fields: vec![("x".into(), "number".into()), ("y".into(), "number".into())] },
    ];
    assert_eq!(
        ts_union("Cmd", &v),
        r#"export type Cmd = { type: "Stop" } | { type: "Move"; x: number; y: number };"#
    );
}

#[test]
fn object_keeps_key_order() {
    let s = json_object(&[("filter_by", json!(["a\"b"])), ("sort_by", json!([])), ("max_clients", json!(4))]);
    assert_eq!(s, r#"{"filter_by":["a\"b"],"sort_by":[],"max_clients":4}"#);
    assert!(serde_json::from_str::<Value>(&s).is_ok());
}

#[test]
fn encode_decode_tokens_use_wire() {
    let p = Paths { wire: quote! { ::w }, vec2: quote! { V2 }, vec3: quote! { V3 } };
    let id = Ident::new("a", Span::call_site());
    let r = Ident::new("r", Span::call_site());
    let t = WireTy::Vec(Box::new(WireTy::Str));
    assert!(t.encode(&id, &p).to_string().contains("put_count_u16"));
    assert!(t.decode(&id, &r, &p).to_string().contains("str_u8"));
}

#[test]
fn vec_paths_and_nesting() {
    for ty in [quote! { ::std::vec::Vec<u8> }, quote! { alloc::vec::Vec<u8> }, quote! { Vec < u8 > }] {
        assert_eq!(class(ty).unwrap().tag(), "vec:u8");
    }
    for ty in [
        quote! { Vec<Vec<u8>> },
        quote! { Vec<std::vec::Vec<u8>> },
        quote! { Vec<alloc::vec::Vec<u8>> },
        quote! { std::vec::Vec<Vec<u8>> },
        quote! { Vec<::std::vec::Vec<u8>> },
        quote! { Vec<> },
        quote! { Vec<Option<u8>> },
    ] {
        assert!(class(ty.clone()).is_err(), "{ty}");
    }
    assert_eq!(ts_type(&quote! { Vec<Vec<u8>> }), "unknown");
    assert_eq!(ts_type(&quote! { Vec<Foo> }), "unknown[]");
    assert_eq!(vec_element(&quote! { Vec<u8> }).unwrap().to_string(), "u8");
    assert!(vec_element(&quote! { Vec<Vec<u8>> }).is_none());
    assert!(vec_element(&quote! { u8 }).is_none());
}

#[test]
fn every_variant_tag_ts_and_flags() {
    for s in Scalar::ALL {
        let ty: TokenStream = s.name().parse().unwrap();
        let w = class(ty.clone()).unwrap();
        assert_eq!(w.tag(), s.name());
        assert!(!w.is_vec());
        assert_eq!(ts_type(&ty), s.ts());
        assert_eq!(class(quote! { ::#ty }).unwrap(), w);
        let v = class(quote! { Vec<#ty> }).unwrap();
        assert!(v.is_vec());
        assert_eq!(v.tag(), format!("vec:{}", s.name()));
    }
    assert_eq!(WireTy::Vec2.tag(), "vec2");
    assert_eq!(WireTy::Vec3.tag(), "vec3");
    assert_eq!(WireTy::Str.tag(), "string");
    assert_eq!(ts_type(&quote! { glam::Vec3 }), "{ x: number; y: number; z: number }");
    assert_eq!(ts_type(&quote! { &str }), "string");
    assert_eq!(ts_type(&quote! { Vec<String> }), "string[]");
    assert_eq!(ts_type(&quote! { alloc::string::String }), "string");
    assert_eq!(class(quote! { alloc::string::String }), Ok(WireTy::Str));
    assert_eq!(type_key(&quote! { Vec < u8 > }), "Vec<u8>");
}

#[test]
fn encode_decode_all_variants_emit_tokens() {
    let p = Paths { wire: quote! { ::w }, vec2: quote! { V2 }, vec3: quote! { V3 } };
    let id = Ident::new("a", Span::call_site());
    let r = Ident::new("r", Span::call_site());
    let mut all = vec![WireTy::Vec2, WireTy::Vec3, WireTy::Str];
    all.extend(Scalar::ALL.into_iter().map(WireTy::Num));
    all.push(WireTy::Vec(Box::new(WireTy::Vec3)));
    for w in all {
        let e = w.encode(&id, &p).to_string();
        let d = w.decode(&id, &r, &p).to_string();
        assert!(e.contains("WriteExt") && (d.contains("let a") || d.contains("let mut a")), "{w:?}");
    }
    assert!(WireTy::Num(Scalar::F32).decode(&id, &r, &p).to_string().contains("f32_finite"));
    assert!(WireTy::Num(Scalar::Bool).encode(&id, &p).to_string().contains("put_bool"));
}

#[test]
fn reserved_and_odd_names_stay_valid_json_and_ts() {
    let names = ["type", "fn", "", "\u{0}", "é\u{1F600}", "a\"b", "</script>"];
    let v: Vec<Variant> = names
        .iter()
        .map(|n| Variant { name: (*n).into(), fields: vec![((*n).into(), "vec:string".into())] })
        .collect();
    let parsed: Value = serde_json::from_str(&variants_schema(&v)).unwrap();
    for (i, n) in names.iter().enumerate() {
        assert_eq!(parsed[i][0], *n);
        assert_eq!(parsed[i][1][0][0], *n);
    }
    assert_eq!(variants_schema(&[]), "[]");
    assert_eq!(ts_union("E", &[]), "export type E = ;");
    for n in names {
        let s = json_str(n);
        assert_eq!(serde_json::from_str::<String>(&s).unwrap(), n);
    }
    assert_eq!(json_object(&[]), "{}");
}

#[test]
fn ts_union_escapes_tag() {
    let v = [Variant { name: "a\"b".into(), fields: vec![("x".into(), "number[]".into())] }];
    assert_eq!(ts_union("E", &v), r#"export type E = { type: "a\"b"; x: number[] };"#);
}
