//! Codegen for `#[derive(CygInput)]` client -> server typed commands using `venial`.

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
            return Error::new_at_tokens(other, "CygInput only supports enums").to_compile_error();
        }
    };
    let codec = match enum_codec::build(&e, "CygInput") {
        Ok(c) => c,
        Err(err) => return err.to_compile_error(),
    };

    let name = &e.name;
    let encode_arms = &codec.encode_arms;
    let decode_body = enum_codec::decode_body(&codec.decode_arms);
    let schema_json = &codec.schema_json;
    let ts_def = &codec.ts_def;

    quote! {
        impl engine_sdk::CygInput for #name {
            fn encode_input(&self) -> Vec<u8> {
                let mut __out = Vec::with_capacity(16);
                match self {
                    #(#encode_arms)*
                }
                __out
            }

            fn decode_input(bytes: &[u8]) -> Option<Self> {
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
