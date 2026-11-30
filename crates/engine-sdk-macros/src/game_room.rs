//! Codegen for `#[game_room]` on `impl GameRoom for MyRoom` using `venial`.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::quote;
use venial::{Error, Item};

#[derive(Default)]
struct RoomMetaAttr {
    filter_by: Vec<String>,
    sort_by: Vec<String>,
    max_clients: Option<u32>,
    msg_ty: Option<TokenTree>,
    server_msg_ty: Option<TokenTree>,
    input_ty: Option<TokenTree>,
    backend_ty: Option<TokenTree>,
    manual_sync: bool,
}

fn unquote_str(tt: &TokenTree) -> Option<String> {
    if let TokenTree::Literal(lit) = tt {
        let s = lit.to_string();
        if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
            return Some(s[1..s.len() - 1].to_owned());
        }
    }
    None
}

fn parse_str_list(tt: &TokenTree) -> Result<Vec<String>, TokenStream> {
    let TokenTree::Group(g) = tt else {
        return Err(Error::new_at_tokens(tt, "expected string array `[\"a\", \"b\"]`").to_compile_error());
    };
    if g.delimiter() != Delimiter::Bracket {
        return Err(Error::new_at_tokens(tt, "expected `[...]`").to_compile_error());
    }
    let mut out = Vec::new();
    for item in g.stream() {
        match item {
            TokenTree::Punct(ref p) if p.as_char() == ',' => {}
            ref other => {
                let s = unquote_str(other).ok_or_else(|| {
                    Error::new_at_tokens(other, "expected string literal").to_compile_error()
                })?;
                out.push(s);
            }
        }
    }
    Ok(out)
}

fn parse_attr(attr: TokenStream) -> Result<RoomMetaAttr, TokenStream> {
    let mut meta = RoomMetaAttr::default();
    let tokens: Vec<TokenTree> = attr.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        let TokenTree::Ident(ref key) = tokens[i] else {
            if matches!(tokens[i], TokenTree::Punct(ref p) if p.as_char() == ',') {
                i += 1;
                continue;
            }
            return Err(Error::new_at_tokens(&tokens[i], "expected attribute key").to_compile_error());
        };
        if key.to_string() == "manual_sync" {
            if matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=') {
                return Err(Error::new_at_tokens(
                    &tokens[i + 1],
                    "`manual_sync` is a flag and does not take `= ...`",
                )
                .to_compile_error());
            }
            meta.manual_sync = true;
            i += 1;
            continue;
        }
        let eq = tokens.get(i + 1).ok_or_else(|| {
            Error::new_at_tokens(key, "expected `=` after key").to_compile_error()
        })?;
        if !matches!(eq, TokenTree::Punct(p) if p.as_char() == '=') {
            return Err(Error::new_at_tokens(eq, "expected `=`").to_compile_error());
        }
        let val = tokens.get(i + 2).ok_or_else(|| {
            Error::new_at_tokens(eq, "expected value after `=`").to_compile_error()
        })?;
        match key.to_string().as_str() {
            "filter_by" => meta.filter_by = parse_str_list(val)?,
            "sort_by" => meta.sort_by = parse_str_list(val)?,
            "max_clients" => {
                let TokenTree::Literal(lit) = val else {
                    return Err(Error::new_at_tokens(val, "expected integer").to_compile_error());
                };
                let n: u32 = lit.to_string().parse().map_err(|_| {
                    Error::new_at_tokens(val, "expected positive integer").to_compile_error()
                })?;
                meta.max_clients = Some(n);
            }
            "msg" => {
                meta.msg_ty = Some(val.clone());
            }
            "server_msg" => {
                meta.server_msg_ty = Some(val.clone());
            }
            "input" => {
                meta.input_ty = Some(val.clone());
            }
            "backend" => {
                meta.backend_ty = Some(val.clone());
            }
            other => {
                return Err(Error::new_at_tokens(
                    key,
                    format!("unknown #[game_room] option `{other}` (expected filter_by, sort_by, max_clients, msg, server_msg, input, backend, manual_sync)"),
                )
                .to_compile_error());
            }
        }
        i += 3;
    }
    Ok(meta)
}

pub fn expand(attr_tokens: TokenStream, item_tokens: TokenStream) -> TokenStream {
    let meta = match parse_attr(attr_tokens) {
        Ok(m) => m,
        Err(err) => return err,
    };
    let parsed = match venial::parse_item(item_tokens.clone()) {
        Ok(item) => item,
        Err(e) => return e.to_compile_error(),
    };
    let mut imp = match parsed {
        Item::Impl(imp) => imp,
        other => {
            return Error::new_at_tokens(other, "#[game_room] must be placed on `impl GameRoom for ...`")
                .to_compile_error();
        }
    };
    let has_options_type = imp.body_items.iter().any(|m| {
        matches!(m, venial::ImplMember::AssocType(t) if t.name.to_string() == "Options")
    });
    let item_out = if has_options_type {
        item_tokens
    } else {
        if let Ok(Item::Impl(dummy)) = venial::parse_item(quote! { impl __Dummy { type Options = (); } })
            && let Some(opt_member) = dummy.body_items.into_iter().next()
        {
            imp.body_items.insert(0, opt_member);
        }
        quote! { #imp }
    };
    let ty = &imp.self_ty;

    let meta_exports = if meta.filter_by.is_empty() && meta.sort_by.is_empty() && meta.max_clients.is_none() {
        quote! {}
    } else {
        let mut pairs = vec![
            ("filter_by", serde_json::json!(meta.filter_by)),
            ("sort_by", serde_json::json!(meta.sort_by)),
        ];
        if let Some(n) = meta.max_clients {
            pairs.push(("max_clients", serde_json::json!(n)));
        }
        let json = cyg_macro_support::schema::json_object(&pairs);
        let bytes = json.as_bytes();
        let len = bytes.len() as i32;
        let byte_lit = proc_macro2::Literal::byte_string(bytes);
        quote! {
            static __CYG_ROOM_META: &[u8] = #byte_lit;

            #[unsafe(no_mangle)]
            pub extern "C" fn cyg_room_meta_ptr() -> i32 {
                __CYG_ROOM_META.as_ptr() as i32
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn cyg_room_meta_len() -> i32 {
                #len
            }
        }
    };

    let join_schema_send = if let Some(msg_ty) = &meta.msg_ty {
        quote! {
            client.send_raw(
                "__bin_schema",
                <#msg_ty as engine_sdk::CygMessage>::schema_json().as_bytes(),
            );
        }
    } else {
        quote! {}
    };

    let join_server_schema_send = if let Some(server_ty) = &meta.server_msg_ty {
        quote! {
            client.send_raw(
                "__server_schema",
                <#server_ty as engine_sdk::CygMessage>::schema_json().as_bytes(),
            );
        }
    } else {
        quote! {}
    };

    let join_input_schema_send = if let Some(input_ty) = &meta.input_ty {
        quote! {
            client.send_raw(
                "__input_schema",
                <#input_ty as engine_sdk::CygInput>::schema_json().as_bytes(),
            );
        }
    } else {
        quote! {}
    };

    let msg_dispatch = if let Some(msg_ty) = &meta.msg_ty {
        quote! {
            if !consumed {
                if let Some(__typed_msg) = <#msg_ty as engine_sdk::CygMessage>::decode_envelope_msg(msg_type, body) {
                    r.on_message(&engine_sdk::RoomContext, client, __typed_msg);
                } else {
                    <#ty as engine_sdk::GameRoom>::on_message(
                        r,
                        &engine_sdk::RoomContext,
                        client,
                        msg_type,
                        body,
                    );
                }
            }
        }
    } else {
        quote! {
            if !consumed {
                <#ty as engine_sdk::GameRoom>::on_message(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                    msg_type,
                    body,
                );
            }
        }
    };

    let backend_dispatch = if let Some(backend_ty) = &meta.backend_ty {
        quote! {
            const _: fn(&mut #ty, &engine_sdk::RoomContext, #backend_ty) = #ty::on_backend;
            if let Some(__typed_backend) = <#backend_ty as engine_sdk::CygBackend>::decode_backend(event, &data) {
                r.on_backend(&ctx, __typed_backend);
                return;
            }
        }
    } else {
        quote! {}
    };

    let (auto_sync_helpers, auto_sync_snapshot_expr, auto_sync_tick_expr) = if meta.manual_sync {
        (quote! {}, quote! {}, quote! {})
    } else {
        (
            quote! {
                struct __CygAutoSyncTag<'a, T: ?Sized>(std::cell::Cell<Option<&'a mut T>>);

                trait __CygAutoSyncSpecialized {
                    fn __cyg_snapshot(&self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client);
                    fn __cyg_sync(&self, ctx: &engine_sdk::RoomContext);
                }

                impl<T: engine_sdk::AutoSyncRoom + ?Sized> __CygAutoSyncSpecialized for &__CygAutoSyncTag<'_, T> {
                    #[inline]
                    fn __cyg_snapshot(&self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client) {
                        if let Some(r) = self.0.take() {
                            engine_sdk::AutoSyncRoom::__cyg_auto_snapshot(r, ctx, client);
                        }
                    }
                    #[inline]
                    fn __cyg_sync(&self, ctx: &engine_sdk::RoomContext) {
                        if let Some(r) = self.0.take() {
                            engine_sdk::AutoSyncRoom::__cyg_auto_sync(r, ctx);
                        }
                    }
                }

                trait __CygAutoSyncFallback {
                    #[inline]
                    fn __cyg_snapshot(&self, _ctx: &engine_sdk::RoomContext, _client: engine_sdk::Client) {}
                    #[inline]
                    fn __cyg_sync(&self, _ctx: &engine_sdk::RoomContext) {}
                }

                impl<T: ?Sized> __CygAutoSyncFallback for __CygAutoSyncTag<'_, T> {}
            },
            quote! {
                (&&__CygAutoSyncTag(std::cell::Cell::new(Some(r))))
                    .__cyg_snapshot(&engine_sdk::RoomContext, client);
            },
            quote! {
                (&&__CygAutoSyncTag(std::cell::Cell::new(Some(r))))
                    .__cyg_sync(&engine_sdk::RoomContext);
            },
        )
    };

    quote! {
        #item_out
        #meta_exports
        #auto_sync_helpers

        struct __CygRoomCell(std::cell::UnsafeCell<Option<#ty>>);
        unsafe impl Sync for __CygRoomCell {}

        static __CYG_ROOM_CELL: __CygRoomCell = __CygRoomCell(std::cell::UnsafeCell::new(None));

        fn __cyg_with_room<R>(f: impl FnOnce(&mut #ty) -> R) -> R {
            let slot = unsafe { &mut *__CYG_ROOM_CELL.0.get() };
            f(slot.get_or_insert_with(Default::default))
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn alloc(len: i32) -> i32 {
            let mut buf = Vec::<u8>::with_capacity(len.max(0) as usize);
            let ptr = buf.as_mut_ptr();
            std::mem::forget(buf);
            ptr as i32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_create() {
            let host_ver = engine_sdk::abi_version();
            assert!(
                host_ver == engine_sdk::WASM_ABI_VERSION,
                "WASM ABI version mismatch: guest expects {}, host provides {host_ver}",
                engine_sdk::WASM_ABI_VERSION
            );
            engine_sdk::clock::reset_room_clock();
            __cyg_with_room(|r| {
                if let Some(p) = <#ty as engine_sdk::GameRoom>::plugins(r) {
                    p.dispatch_create(&engine_sdk::RoomContext);
                }
                <#ty as engine_sdk::GameRoom>::on_create(r, &engine_sdk::RoomContext);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_auth(player_id: i32) -> i32 {
            let client = engine_sdk::Client::new(player_id);
            let opts = match engine_sdk::client::parse_join_options::<<#ty as engine_sdk::GameRoom>::Options>(client) {
                Ok(opts) => opts,
                Err(msg) => {
                    engine_sdk::abi::report_auth_error(player_id, 400, &msg);
                    return 0;
                }
            };
            __cyg_with_room(|r| {
                match <#ty as engine_sdk::GameRoom>::on_auth(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                    &opts,
                ) {
                    Ok(()) => 1,
                    Err(err) => {
                        engine_sdk::abi::report_auth_error(player_id, err.code, &err.message);
                        0
                    }
                }
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_webhook(request_id: i32, status: i32, ptr: i32, len: i32) {
            let body = unsafe { engine_sdk::abi::take_guest_buf(ptr, len) };
            __cyg_with_room(|r| {
                <#ty as engine_sdk::GameRoom>::on_webhook(
                    r,
                    &engine_sdk::RoomContext,
                    request_id,
                    status,
                    &body,
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_backend(ev_ptr: i32, ev_len: i32, ptr: i32, len: i32) {
            let ev = unsafe { engine_sdk::abi::take_guest_buf(ev_ptr, ev_len) };
            let data = unsafe { engine_sdk::abi::take_guest_buf(ptr, len) };
            let event = core::str::from_utf8(&ev).unwrap_or("");
            __cyg_with_room(|r| {
                let ctx = engine_sdk::RoomContext;
                #backend_dispatch
                <#ty as engine_sdk::GameRoom>::on_backend_event(r, &ctx, event, &data);
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_join(player_id: i32) {
            let client = engine_sdk::Client::new(player_id);
            let options = engine_sdk::client::parse_join_options::<<#ty as engine_sdk::GameRoom>::Options>(client)
                .unwrap_or_default();
            __cyg_with_room(|r| {
                #join_schema_send
                #join_server_schema_send
                #join_input_schema_send
                if let Some(p) = <#ty as engine_sdk::GameRoom>::plugins(r) {
                    p.dispatch_join(&engine_sdk::RoomContext, client);
                }
                <#ty as engine_sdk::GameRoom>::on_join(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                    options,
                );
                #auto_sync_snapshot_expr
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_tick(tick: i32, dt: f32) {
            __cyg_with_room(|r| {
                if let Some(p) = <#ty as engine_sdk::GameRoom>::plugins(r) {
                    p.dispatch_tick(&engine_sdk::RoomContext, tick, dt);
                }
                <#ty as engine_sdk::GameRoom>::on_tick(r, &engine_sdk::RoomContext, tick, dt);
                engine_sdk::clock::tick_room_clock((dt as f64) * 1000.0, |timer_id| {
                    <#ty as engine_sdk::GameRoom>::on_timer(r, &engine_sdk::RoomContext, timer_id);
                });
                <#ty as engine_sdk::GameRoom>::auto_sync(r, &engine_sdk::RoomContext);
                #auto_sync_tick_expr
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_command(player_id: i32, number: i32, ptr: i32, len: i32) {
            let payload = unsafe { engine_sdk::abi::take_guest_buf(ptr, len) };
            let client = engine_sdk::Client::new(player_id);
            __cyg_with_room(|r| {
                <#ty as engine_sdk::GameRoom>::on_command(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                    number as u32,
                    &payload,
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_input(player_id: i32, ptr: i32, len: i32) {
            let payload = unsafe { engine_sdk::abi::take_guest_buf(ptr, len) };
            let client = engine_sdk::Client::new(player_id);
            __cyg_with_room(|r| {
                if let Some(engine_sdk::Envelope::Message { msg_type, payload: body }) =
                    engine_sdk::decode_envelope(&payload)
                {
                    let consumed = <#ty as engine_sdk::GameRoom>::plugins(r).is_some_and(|p| {
                        p.dispatch_message(&engine_sdk::RoomContext, client, msg_type, body)
                    });
                    #msg_dispatch
                } else {
                    <#ty as engine_sdk::GameRoom>::on_input(
                        r,
                        &engine_sdk::RoomContext,
                        client,
                        &payload,
                    );
                }
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_drop(player_id: i32) {
            __cyg_with_room(|r| {
                <#ty as engine_sdk::GameRoom>::on_drop(
                    r,
                    &engine_sdk::RoomContext,
                    engine_sdk::Client::new(player_id),
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_reconnect(player_id: i32) {
            let client = engine_sdk::Client::new(player_id);
            __cyg_with_room(|r| {
                <#ty as engine_sdk::GameRoom>::on_reconnect(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                );
                #auto_sync_snapshot_expr
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_leave(player_id: i32, consented: i32) {
            let client = engine_sdk::Client::new(player_id);
            __cyg_with_room(|r| {
                if let Some(p) = <#ty as engine_sdk::GameRoom>::plugins(r) {
                    p.dispatch_leave(&engine_sdk::RoomContext, client);
                }
                <#ty as engine_sdk::GameRoom>::on_leave(
                    r,
                    &engine_sdk::RoomContext,
                    client,
                    consented != 0,
                );
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_dispose() {
            __cyg_with_room(|r| {
                if let Some(p) = <#ty as engine_sdk::GameRoom>::plugins(r) {
                    p.dispatch_dispose(&engine_sdk::RoomContext);
                }
                <#ty as engine_sdk::GameRoom>::on_dispose(r, &engine_sdk::RoomContext);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_msg_is_its_own_option() {
        let attr: TokenStream = quote! { msg = ClientMsg, server_msg = ServerMsg, input = Cmd };
        let meta = parse_attr(attr).ok().expect("parses");
        assert_eq!(meta.msg_ty.unwrap().to_string(), "ClientMsg");
        assert_eq!(meta.server_msg_ty.unwrap().to_string(), "ServerMsg");
        assert_eq!(meta.input_ty.unwrap().to_string(), "Cmd");
    }
}
