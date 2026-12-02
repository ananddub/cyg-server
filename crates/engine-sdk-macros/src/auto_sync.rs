//! Codegen for `#[derive(AutoSync)]` and `#[sync]` room fields using `venial`.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use venial::{Attribute, Error, Fields, Item};

fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|a| a.path.last().is_some_and(|p| p.to_string() == name))
}

pub fn expand(input: TokenStream) -> TokenStream {
    let item = match venial::parse_item(input) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let s = match item {
        Item::Struct(s) => s,
        other => {
            return Error::new_at_tokens(other, "AutoSync only supports structs").to_compile_error();
        }
    };
    let named = match &s.fields {
        Fields::Named(named) => named,
        _ => {
            return Error::new_at_span(
                Span::call_site(),
                "AutoSync only supports structs with named fields",
            )
            .to_compile_error();
        }
    };

    let name = &s.name;
    let sync_fields: Vec<_> = named
        .fields
        .iter()
        .filter(|(f, _)| has_attr(&f.attributes, "sync"))
        .map(|(f, _)| &f.name)
        .collect();

    let view_field = named
        .fields
        .iter()
        .find(|(f, _)| has_attr(&f.attributes, "view"))
        .map(|(f, _)| &f.name);

    let (sync_all_body, snapshot_all_body) = if let Some(vf) = view_field {
        (
            quote! {
                let net = ctx.net();
                let view = &mut self.#vf;
                #(
                    engine_sdk::Syncable::flush_with_view(&mut self.#sync_fields, &net, view);
                )*
            },
            quote! {
                let net = ctx.net();
                let pid = client.id();
                let view = &self.#vf;
                #(
                    engine_sdk::Syncable::send_snapshot_with_view(&self.#sync_fields, &net, pid, view);
                )*
            },
        )
    } else {
        (
            quote! {
                let net = ctx.net();
                #(
                    engine_sdk::Syncable::flush_to(&mut self.#sync_fields, &net);
                )*
            },
            quote! {
                let net = ctx.net();
                let pid = client.id();
                #(
                    engine_sdk::Syncable::send_snapshot_to(&self.#sync_fields, &net, pid);
                )*
            },
        )
    };

    quote! {
        impl #name {
            /// Give every `#[sync]` field its own entity-id block / id in field order (see `engine_sdk::EntityBinder`).
            /// `#[game_room]` calls this when the room is created; call it yourself only when you drive the room by hand.
            pub fn bind_ids(&mut self) {
                let mut __binder = engine_sdk::EntityBinder::new(0 #( + engine_sdk::EntityBinder::is_map(&self.#sync_fields) )*);
                #( __binder.bind(&mut self.#sync_fields); )*
            }

            #[inline]
            pub fn sync_all(&mut self, ctx: &engine_sdk::RoomContext) {
                #sync_all_body
            }

            #[inline]
            pub fn sync_with_view(&mut self, ctx: &engine_sdk::RoomContext, view: &mut engine_sdk::StateView) {
                let net = ctx.net();
                #(
                    engine_sdk::Syncable::flush_with_view(&mut self.#sync_fields, &net, view);
                )*
            }

            #[inline]
            pub fn snapshot_all(&self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client) {
                #snapshot_all_body
            }

            #[inline]
            pub fn snapshot_with_view(
                &self,
                ctx: &engine_sdk::RoomContext,
                client: engine_sdk::Client,
                view: &engine_sdk::StateView,
            ) {
                let net = ctx.net();
                let pid = client.id();
                #(
                    engine_sdk::Syncable::send_snapshot_with_view(&self.#sync_fields, &net, pid, view);
                )*
            }
        }

        impl engine_sdk::AutoSyncRoom for #name {
            #[inline]
            fn __cyg_auto_snapshot(&self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client) {
                self.snapshot_all(ctx, client);
            }

            #[inline]
            fn __cyg_auto_sync(&mut self, ctx: &engine_sdk::RoomContext) {
                self.sync_all(ctx);
            }

            fn __cyg_bind_ids(&mut self) {
                self.bind_ids();
            }
        }
    }
}
