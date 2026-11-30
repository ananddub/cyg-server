//! The binary codec + schema/TS emission shared by `#[derive(CygInput)]` and `#[derive(CygMessage)]`.

use cyg_macro_support::schema::{Variant, ts_union, variants_schema};
use cyg_macro_support::{Paths, WireTy, ts_type};
use proc_macro2::{Ident, Span, TokenStream};
use quote::quote;
use venial::{Enum, Error, Fields};

/// What a derive needs from one variant beyond the shared codec.
pub(crate) struct VariantInfo {
    pub ident: Ident,
    /// `(field ident, field type tokens)`; empty for a unit variant.
    pub fields: Vec<(Ident, TokenStream)>,
    pub is_unit: bool,
}

pub(crate) struct EnumCodec {
    pub variants: Vec<VariantInfo>,
    /// `Self::V { .. } => { __out.push(idx); ..encode.. }`
    pub encode_arms: Vec<TokenStream>,
    /// `idx => { ..decode.. Some(Self::V { .. }) }`
    pub decode_arms: Vec<TokenStream>,
    pub schema_json: String,
    pub ts_def: String,
}

pub(crate) fn paths() -> Paths {
    Paths {
        wire: quote! { engine_sdk::wire },
        vec2: quote! { engine_sdk::Vec2 },
        vec3: quote! { engine_sdk::Vec3 },
    }
}

/// Build the codec for `e`; `derive` is the macro's name for errors.
pub(crate) fn build(e: &Enum, derive: &str) -> Result<EnumCodec, Error> {
    if e.variants.len() > u8::MAX as usize {
        return Err(Error::new_at_tokens(e, format!("{derive} supports at most 255 variants")));
    }
    let p = paths();
    let r = Ident::new("__r", Span::call_site());
    let n = e.variants.len();
    let mut out = EnumCodec {
        variants: Vec::with_capacity(n),
        encode_arms: Vec::with_capacity(n),
        decode_arms: Vec::with_capacity(n),
        schema_json: String::new(),
        ts_def: String::new(),
    };
    let mut schema = Vec::with_capacity(n);
    let mut ts = Vec::with_capacity(n);

    for (idx, (variant, _)) in e.variants.iter().enumerate() {
        let idx_u8 = idx as u8;
        let vname = &variant.name;
        match &variant.fields {
            Fields::Unit => {
                out.encode_arms.push(quote! { Self::#vname => { __out.push(#idx_u8); } });
                out.decode_arms.push(quote! { #idx_u8 => Some(Self::#vname), });
                schema.push(Variant { name: vname.to_string(), fields: vec![] });
                ts.push(Variant { name: vname.to_string(), fields: vec![] });
                out.variants.push(VariantInfo { ident: vname.clone(), fields: vec![], is_unit: true });
            }
            Fields::Named(named) => {
                let mut idents = Vec::with_capacity(named.fields.len());
                let mut enc = Vec::with_capacity(named.fields.len());
                let mut dec = Vec::with_capacity(named.fields.len());
                let mut schema_fields = Vec::with_capacity(named.fields.len());
                let mut ts_fields = Vec::with_capacity(named.fields.len());
                let mut infos = Vec::with_capacity(named.fields.len());
                for (f, _) in named.fields.iter() {
                    let fid = &f.name;
                    let fty = &f.ty;
                    let ty_tokens = quote! { #fty };
                    let wire = WireTy::classify(&ty_tokens, derive)
                        .map_err(|msg| Error::new_at_tokens(f, msg))?;
                    enc.push(wire.encode(fid, &p));
                    dec.push(wire.decode(fid, &r, &p));
                    schema_fields.push((fid.to_string(), wire.tag()));
                    ts_fields.push((fid.to_string(), ts_type(&ty_tokens)));
                    idents.push(fid.clone());
                    infos.push((fid.clone(), ty_tokens));
                }
                out.encode_arms.push(quote! {
                    Self::#vname { #(#idents),* } => {
                        __out.push(#idx_u8);
                        #(#enc)*
                    }
                });
                out.decode_arms.push(quote! {
                    #idx_u8 => {
                        #(#dec)*
                        Some(Self::#vname { #(#idents),* })
                    }
                });
                schema.push(Variant { name: vname.to_string(), fields: schema_fields });
                ts.push(Variant { name: vname.to_string(), fields: ts_fields });
                out.variants.push(VariantInfo { ident: vname.clone(), fields: infos, is_unit: false });
            }
            Fields::Tuple(_) => {
                return Err(Error::new_at_tokens(
                    variant,
                    format!("{derive} only supports unit and named-field variants"),
                ));
            }
        }
    }
    out.schema_json = variants_schema(&schema);
    out.ts_def = ts_union(&e.name.to_string(), &ts);
    Ok(out)
}

/// `fn <decode_fn>(bytes) -> Option<Self>` over `decode_arms`.
pub(crate) fn decode_body(decode_arms: &[TokenStream]) -> TokenStream {
    let wire = paths().wire;
    quote! {
        let (&__tag, __rest) = bytes.split_first()?;
        #[allow(unused_mut)]
        let mut __r = #wire::Reader::new(__rest);
        match __tag {
            #(#decode_arms)*
            _ => None,
        }
    }
}
