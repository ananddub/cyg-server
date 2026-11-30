//! Codegen for `#[derive(CygMessage)]` server -> client typed events using `venial`.

use proc_macro2::TokenStream;
use quote::quote;
use venial::{Error, Item};

use crate::enum_codec;

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let e = match item {
        Item::Enum(e) => e,
        other => {
            return Error::new_at_tokens(other, "CygMessage only supports enums").to_compile_error();
        }
    };
    let codec = match enum_codec::build(&e, "CygMessage") {
        Ok(c) => c,
        Err(err) => return err.to_compile_error(),
    };

    let name = &e.name;
    let enum_name_str = name.to_string();
    let variant_names: Vec<String> = codec.variants.iter().map(|v| v.ident.to_string()).collect();
    let mut event_name_arms = Vec::with_capacity(codec.variants.len());
    let mut encode_arms = Vec::with_capacity(codec.variants.len());
    for v in &codec.variants {
        let vname = &v.ident;
        let vname_str = vname.to_string();
        if v.is_unit {
            event_name_arms.push(quote! { Self::#vname => #vname_str });
            encode_arms.push(quote! { Self::#vname => b"{}".to_vec() });
            continue;
        }
        let idents: Vec<_> = v.fields.iter().map(|(id, _)| id).collect();
        let field_defs = v.fields.iter().map(|(id, ty)| quote! { #id: &'a #ty });
        event_name_arms.push(quote! { Self::#vname { .. } => #vname_str });
        encode_arms.push(quote! {
            Self::#vname { #(#idents),* } => {
                #[derive(engine_sdk::serde::Serialize)]
                #[serde(crate = "engine_sdk::serde")]
                struct __Payload<'a> {
                    #(#field_defs),*
                }
                engine_sdk::serde_json::to_vec(&__Payload { #(#idents),* })
                    .unwrap_or_else(|_| b"{}".to_vec())
            }
        });
    }

    let bin_encode_arms = &codec.encode_arms;
    let decode_body = enum_codec::decode_body(&codec.decode_arms);
    let schema_json = &codec.schema_json;
    let ts_def = &codec.ts_def;

    quote! {
        impl engine_sdk::CygMessage for #name {
            fn register() {
                engine_sdk::messages::register_messages(
                    #enum_name_str,
                    &[ #(#variant_names),* ],
                );
            }

            fn event_name(&self) -> &'static str {
                match self {
                    #(#event_name_arms),*
                }
            }

            fn encode_event_json(&self) -> Vec<u8> {
                match self {
                    #(#encode_arms),*
                }
            }

            fn encode_bin(&self) -> Vec<u8> {
                let mut __out = Vec::with_capacity(16);
                match self {
                    #(#bin_encode_arms)*
                }
                __out
            }

            fn decode_bin(bytes: &[u8]) -> Option<Self> {
                #decode_body
            }

            fn schema_json() -> &'static str {
                #schema_json
            }

            fn ts_definition() -> &'static str {
                #ts_def
            }
        }
    }
}
