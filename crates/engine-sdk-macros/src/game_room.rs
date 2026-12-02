//! Codegen for `#[game_room]` on `impl GameRoom for MyRoom` using `venial`.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::quote;
use venial::{Error, Item};

#[derive(Default)]
struct RoomMetaAttr {
    filter_by: Vec<String>,
    sort_by: Vec<String>,
    max_clients: Option<u32>,
    msg_ty: Option<TokenStream>,
    server_msg_ty: Option<TokenStream>,
    input_ty: Option<TokenStream>,
    backend_ty: Option<TokenStream>,
    options_ty: Option<TokenStream>,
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
        if key == "manual_sync" {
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
        // Value extent: up to the next top-level `,` (commas inside `<...>` generics don't count).
        let mut end = i + 2;
        let mut depth = 0i32;
        while end < tokens.len() {
            if let TokenTree::Punct(p) = &tokens[end] {
                match p.as_char() {
                    '<' => depth += 1,
                    '>' => depth -= 1,
                    ',' if depth <= 0 => break,
                    _ => {}
                }
            }
            end += 1;
        }
        let val_ts: TokenStream = tokens[i + 2..end].iter().cloned().collect();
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
                meta.msg_ty = Some(val_ts);
            }
            "server_msg" => {
                meta.server_msg_ty = Some(val_ts);
            }
            "input" => {
                meta.input_ty = Some(val_ts);
            }
            "options" => {
                meta.options_ty = Some(val_ts);
            }
            "backend" => {
                meta.backend_ty = Some(val_ts);
            }
            other => {
                return Err(Error::new_at_tokens(
                    key,
                    format!("unknown #[game_room] option `{other}` (expected filter_by, sort_by, max_clients, msg, server_msg, input, backend, options, manual_sync)"),
                )
                .to_compile_error());
            }
        }
        i = end;
    }
    Ok(meta)
}

/// Last top-level identifier of a type once a leading `&` / lifetime / `mut` is stripped
/// (`&engine_sdk::RoomContext` -> `RoomContext`, `&[u8]` -> none).
fn last_ident(ty: &TokenStream) -> Option<String> {
    let toks: Vec<TokenTree> = strip_ref(ty.clone()).into_iter().collect();
    toks.iter().rev().find_map(|t| match t {
        TokenTree::Ident(i) => Some(i.to_string()),
        _ => None,
    })
}

fn is_shared_ref(ty: &TokenStream) -> bool {
    let mut it = ty.clone().into_iter();
    matches!(it.next(), Some(TokenTree::Punct(p)) if p.as_char() == '&')
        && !matches!(it.next(), Some(TokenTree::Ident(i)) if i == "mut")
}

fn is_ctx_ty(ty: &TokenStream) -> bool {
    is_shared_ref(ty) && last_ident(ty).as_deref() == Some("RoomContext")
}

fn is_client_ty(ty: &TokenStream) -> bool {
    last_ident(ty).as_deref() == Some("Client") && !is_shared_ref(ty)
}

/// A `#[on_step]` fn with a `Client` parameter is the typed per-input step
/// `([ctx,] client, number: u32, &Input)`; the classic pure step is `([ctx,] [tick,] [dt])`.
fn is_typed_step(f: &venial::Function) -> bool {
    typed_param_types(f).iter().any(is_client_ty)
}

/// Parameter slots of a hook method, in call order (shape-classified, see [`match_params`]).
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `&RoomContext` (optional)
    Ctx,
    /// `Client`
    Client,
    /// `tick: i32` (optional)
    Tick,
    /// `dt: f32` (optional)
    Dt,
    /// `consented: bool` (optional)
    Consented,
    /// `number: u32` (required)
    Number,
    /// the hook's payload (options, message, input, bytes, ...): always required, any type
    Data,
}

impl Kind {
    fn optional(self) -> bool {
        matches!(self, Kind::Ctx | Kind::Tick | Kind::Dt | Kind::Consented)
    }
    fn describe(self) -> &'static str {
        match self {
            Kind::Ctx => "`&RoomContext`",
            Kind::Client => "`Client`",
            Kind::Tick => "`tick: i32`",
            Kind::Dt => "`dt: f32`",
            Kind::Consented => "`consented: bool`",
            Kind::Number => "`number: u32`",
            Kind::Data => "the hook's payload parameter",
        }
    }
    fn accepts(self, ty: &TokenStream) -> bool {
        let id = last_ident(ty);
        let plain = !is_shared_ref(ty);
        match self {
            Kind::Ctx => is_ctx_ty(ty),
            Kind::Client => is_client_ty(ty),
            Kind::Tick => plain && id.as_deref() == Some("i32"),
            Kind::Dt => plain && id.as_deref() == Some("f32"),
            Kind::Consented => plain && id.as_deref() == Some("bool"),
            Kind::Number => plain && id.as_deref() == Some("u32"),
            Kind::Data => true,
        }
    }
}

/// Match the user's typed params (after `self`) against the hook's canonical slots, in order.
/// Optional slots (`&RoomContext`, `tick`, `dt`, `consented`) may be left out; everything else must be
/// present. Returns the call arguments (`exprs[i]` for every slot the user kept).
fn match_params(
    f: &venial::Function,
    hook: &str,
    slots: &[(Kind, TokenStream)],
) -> Result<Vec<TokenStream>, TokenStream> {
    let sig = || {
        slots
            .iter()
            .map(|(k, _)| if k.optional() { format!("[{}]", k.describe()) } else { k.describe().to_owned() })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut args = Vec::new();
    let mut cursor = 0;
    for p in f.params.items() {
        let venial::FnParam::Typed(t) = p else { continue };
        let ty: TokenStream = t.ty.tokens.iter().cloned().collect();
        loop {
            let Some((kind, expr)) = slots.get(cursor) else {
                return Err(Error::new_at_tokens(
                    &t.name,
                    format!("#[{hook}]: unexpected or out-of-order parameter `{}`; expected (in order): {}", t.name, sig()),
                )
                .to_compile_error());
            };
            cursor += 1;
            if kind.accepts(&ty) {
                args.push(expr.clone());
                break;
            }
            if !kind.optional() {
                return Err(Error::new_at_tokens(
                    &t.name,
                    format!(
                        "#[{hook}]: parameter `{}` should be {} here; expected (in order): {}",
                        t.name,
                        kind.describe(),
                        sig()
                    ),
                )
                .to_compile_error());
            }
        }
    }
    if let Some((kind, _)) = slots[cursor..].iter().find(|(k, _)| !k.optional()) {
        return Err(Error::new_at_tokens(
            &f.name,
            format!("#[{hook}]: missing required parameter {}; expected (in order): {}", kind.describe(), sig()),
        )
        .to_compile_error());
    }
    Ok(args)
}

const HOOKS: [&str; 11] = [
    "on_create", "on_join", "on_leave", "on_step", "on_message", "on_tick", "on_auth", "on_command",
    "on_input", "on_drop", "on_reconnect",
];

/// Pull every `#[predict]` method out of an inherent room impl (removing the marker) and build the
/// browser half from it: a private forwarder carrying `#[cyg_shared_engine::predict_step]`, which
/// exports `cyg_predict_step` / `cyg_vals_buf` / `cyg_cmd_buf` (and the world exports for a 3-argument
/// step). The method stays an ordinary associated fn, so the server calls the very same code.
/// `#[predict(events = path::to::fn)]` is forwarded to `predict_step`.
fn lower_predict(imp: &mut venial::Impl) -> Result<TokenStream, TokenStream> {
    let ty = imp.self_ty.clone();
    let mut out: Option<TokenStream> = None;
    for m in imp.body_items.iter_mut() {
        let venial::ImplMember::AssocFunction(f) = m else { continue };
        let mut marker: Option<TokenStream> = None;
        f.attributes.retain(|a| {
            let name = a.path.iter().map(|t| t.to_string()).collect::<String>();
            if name.rsplit("::").next() != Some("predict") {
                return true;
            }
            marker = Some(match &a.value {
                venial::AttributeValue::Group(_, toks) => toks.iter().cloned().collect(),
                _ => TokenStream::new(),
            });
            false
        });
        let Some(attr) = marker else { continue };
        if out.is_some() {
            return Err(Error::new_at_tokens(&f.name, "only one #[predict] method per room").to_compile_error());
        }
        if f.params.items().any(|p| matches!(p, venial::FnParam::Receiver(_))) {
            return Err(Error::new_at_tokens(
                &f.name,
                "#[predict] runs in the browser too, so it takes no `self`: `fn step(player: &mut State, cmd: &Input)`",
            )
            .to_compile_error());
        }
        let tys = typed_param_types(f);
        let names: Vec<_> = (0..tys.len()).map(|i| quote::format_ident!("__p{i}")).collect();
        let fname = &f.name;
        out = Some(quote! {
            #[::cyg_shared_engine::predict_step(#attr)]
            fn __cyg_predict_forward(#(#names: #tys),*) {
                <#ty>::#fname(#(#names),*)
            }
        });
    }
    Ok(out.unwrap_or_default())
}

fn hook_name(f: &venial::Function) -> Option<String> {
    f.attributes.iter().find_map(|a| {
        let name = a.path.iter().map(|t| t.to_string()).collect::<String>();
        let name = name.rsplit("::").next().unwrap_or("").to_owned();
        HOOKS.contains(&name.as_str()).then_some(name)
    })
}

fn typed_param_types(f: &venial::Function) -> Vec<TokenStream> {
    f.params
        .items()
        .filter_map(|p| match p {
            venial::FnParam::Typed(t) => Some(t.ty.tokens.iter().cloned().collect::<TokenStream>()),
            _ => None,
        })
        .collect()
}

/// Strip a leading `&`, optional lifetime and `mut` from a type (`&'a mut T` -> `T`).
fn strip_ref(ty: TokenStream) -> TokenStream {
    let toks: Vec<TokenTree> = ty.into_iter().collect();
    let mut i = 0;
    if matches!(toks.first(), Some(TokenTree::Punct(p)) if p.as_char() == '&') {
        i = 1;
        if matches!(toks.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '\'') {
            i += 2;
        }
        if matches!(toks.get(i), Some(TokenTree::Ident(id)) if id == "mut") {
            i += 1;
        }
    }
    toks[i..].iter().cloned().collect()
}

/// Fill `input` / `msg` / `options` from the `#[on_*]` handler signatures when the attribute omits them.
/// Explicit keys always win. The optional `&RoomContext` parameter is ignored when counting.
fn infer_meta(imp: &venial::Impl, meta: &mut RoomMetaAttr) {
    for m in imp.body_items.iter() {
        let venial::ImplMember::AssocFunction(f) = m else { continue };
        let Some(hook) = hook_name(f) else { continue };
        let tys: Vec<TokenStream> = typed_param_types(f).into_iter().filter(|t| !is_ctx_ty(t)).collect();
        match hook.as_str() {
            "on_step" if is_typed_step(f) && meta.input_ty.is_none() => {
                if let Some(t) = tys.last() {
                    meta.input_ty = Some(strip_ref(t.clone()));
                }
            }
            "on_message" if tys.len() == 2 && meta.msg_ty.is_none() => {
                meta.msg_ty = Some(tys[1].clone());
            }
            "on_join" if tys.len() == 2 && meta.options_ty.is_none() => {
                meta.options_ty = Some(tys[1].clone());
            }
            "on_auth" if tys.len() == 2 && meta.options_ty.is_none() => {
                meta.options_ty = Some(strip_ref(tys[1].clone()));
            }
            _ => {}
        }
    }
}

/// Hook method slots in call order; `exprs` are the values the generated forwarder has in scope.
fn hook_slots(hook: &str, typed_step: bool) -> Vec<(Kind, TokenStream)> {
    let ctx = (Kind::Ctx, quote! { ctx });
    let client = (Kind::Client, quote! { client });
    match hook {
        "on_create" => vec![ctx],
        "on_auth" => vec![ctx, client, (Kind::Data, quote! { options })],
        "on_join" => vec![ctx, client, (Kind::Data, quote! { options })],
        "on_leave" => vec![ctx, client, (Kind::Consented, quote! { consented })],
        "on_step" | "on_tick" if !typed_step => {
            vec![ctx, (Kind::Tick, quote! { tick }), (Kind::Dt, quote! { dt })]
        }
        "on_step" => vec![ctx, client, (Kind::Number, quote! { __number }), (Kind::Data, quote! { &input })],
        "on_command" => vec![ctx, client, (Kind::Number, quote! { number }), (Kind::Data, quote! { command })],
        "on_input" => vec![ctx, client, (Kind::Data, quote! { payload })],
        "on_drop" | "on_reconnect" => vec![ctx, client],
        // raw `on_message`
        _ => vec![ctx, client, (Kind::Data, quote! { msg_type }), (Kind::Data, quote! { payload })],
    }
}

/// Lower an inherent `impl Room { #[on_create] fn ... }` into the inherent impl plus a
/// forwarding `impl GameRoom for Room`. Returns the tokens and the typed `on_message` call
/// (fn name + call arguments over `client` / `__typed_msg`).
fn lower_unified(
    imp: &mut venial::Impl,
    meta: &RoomMetaAttr,
) -> Result<(TokenStream, Option<(proc_macro2::Ident, Vec<TokenStream>)>), TokenStream> {
    let ty = imp.self_ty.clone();
    // (hook, method name, call args)
    let mut found: Vec<(String, proc_macro2::Ident, Vec<TokenStream>)> = Vec::new();
    let mut typed_msg_fn = None;
    for m in imp.body_items.iter_mut() {
        let venial::ImplMember::AssocFunction(f) = m else { continue };
        let mut hook = None;
        f.attributes.retain(|a| {
            let name = a.path.iter().map(|t| t.to_string()).collect::<String>();
            let name = name.rsplit("::").next().unwrap_or("").to_owned();
            if HOOKS.contains(&name.as_str()) {
                hook = Some(name);
                false
            } else {
                true
            }
        });
        if let Some(h) = hook {
            if found.iter().any(|(n, ..)| *n == h || (h == "on_step" && n == "on_step_input")) {
                return Err(Error::new_at_tokens(&f.name, format!("duplicate #[{h}] hook"))
                    .to_compile_error());
            }
            if !f.params.items().any(|p| matches!(p, venial::FnParam::Receiver(_))) {
                return Err(Error::new_at_tokens(&f.name, format!("#[{h}] methods take `&mut self`"))
                    .to_compile_error());
            }
            let typed = h == "on_step" && is_typed_step(f) && meta.input_ty.is_some();
            if h == "on_step" && is_typed_step(f) && meta.input_ty.is_none() {
                return Err(Error::new_at_tokens(
                    &f.name,
                    "typed #[on_step] needs an input type: its last parameter `&Input` (or `input = Type` on #[room])",
                )
                .to_compile_error());
            }
            if h == "on_message" && meta.msg_ty.is_some() {
                // typed message: called straight from `on_input` with the decoded enum
                let slots = vec![
                    (Kind::Ctx, quote! { &engine_sdk::RoomContext }),
                    (Kind::Client, quote! { client }),
                    (Kind::Data, quote! { __typed_msg }),
                ];
                typed_msg_fn = Some((f.name.clone(), match_params(f, &h, &slots)?));
                found.push((h, f.name.clone(), Vec::new()));
                continue;
            }
            let args = match_params(f, &h, &hook_slots(&h, typed))?;
            found.push((if typed { "on_step_input".to_owned() } else { h }, f.name.clone(), args));
        }
    }
    let get = |h: &str| found.iter().find(|(n, ..)| n == h).map(|(_, i, a)| (i.clone(), a.clone()));
    let opts = match &meta.options_ty {
        Some(t) => quote! { #t },
        None => quote! { () },
    };
    let mut fwd = Vec::new();
    if let Some((f, a)) = get("on_create") {
        fwd.push(quote! { fn on_create(&mut self, ctx: &engine_sdk::RoomContext) { self.#f(#(#a),*) } });
    }
    if let Some((f, a)) = get("on_auth") {
        fwd.push(quote! {
            fn on_auth(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, options: &Self::Options)
                -> Result<(), engine_sdk::AuthError> { self.#f(#(#a),*) }
        });
    }
    if let Some((f, a)) = get("on_join") {
        fwd.push(quote! {
            fn on_join(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, options: Self::Options) {
                self.#f(#(#a),*)
            }
        });
    }
    if let Some((f, a)) = get("on_leave") {
        fwd.push(quote! {
            fn on_leave(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, consented: bool) {
                self.#f(#(#a),*)
            }
        });
    }
    if let Some((f, a)) = get("on_step") {
        fwd.push(quote! { fn on_step(&mut self, ctx: &engine_sdk::RoomContext, tick: i32, dt: f32) { self.#f(#(#a),*) } });
    }
    if let Some((f, a)) = get("on_tick") {
        fwd.push(quote! { fn on_tick(&mut self, ctx: &engine_sdk::RoomContext, tick: i32, dt: f32) { self.#f(#(#a),*) } });
    }
    if let (Some((f, a)), Some(input_ty)) = (get("on_step_input"), &meta.input_ty) {
        // Typed input: every wire frame is decoded with `CygInput::decode_input` and handed to the step.
        // The SDK resolves `number` (frames without a command number continue the client's own count).
        fwd.push(quote! {
            fn on_command(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, number: u32, command: &[u8]) {
                if let Some(input) = <#input_ty as engine_sdk::CygInput>::decode_input(command) {
                    let __number = engine_sdk::numbering::resolve(client.id(), number);
                    self.#f(#(#a),*)
                }
            }
        });
        if get("on_input").is_none() {
            fwd.push(quote! {
                fn on_input(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, payload: &[u8]) {
                    if let Some(input) = <#input_ty as engine_sdk::CygInput>::decode_input(payload) {
                        let __number = engine_sdk::numbering::resolve(client.id(), engine_sdk::UNNUMBERED);
                        self.#f(#(#a),*)
                    }
                }
            });
        }
    }
    if let Some((f, a)) = get("on_command") {
        fwd.push(quote! {
            fn on_command(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, number: u32, command: &[u8]) {
                self.#f(#(#a),*)
            }
        });
    }
    if let Some((f, a)) = get("on_input") {
        fwd.push(quote! {
            fn on_input(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, payload: &[u8]) {
                self.#f(#(#a),*)
            }
        });
    }
    if let Some((f, a)) = get("on_drop") {
        fwd.push(quote! { fn on_drop(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client) { self.#f(#(#a),*) } });
    }
    if let Some((f, a)) = get("on_reconnect") {
        fwd.push(quote! { fn on_reconnect(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client) { self.#f(#(#a),*) } });
    }
    if let Some((f, a)) = get("on_message")
        && typed_msg_fn.is_none()
    {
        fwd.push(quote! {
            fn on_message(&mut self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client, msg_type: &str, payload: &[u8]) {
                self.#f(#(#a),*)
            }
        });
    }
    // Strip the (now handled) hook attributes from the emitted inherent impl.
    let inherent = quote! { #imp };
    Ok((
        quote! {
            #inherent
            impl engine_sdk::GameRoom for #ty {
                type Options = #opts;
                #(#fwd)*
            }
        },
        typed_msg_fn,
    ))
}

pub fn expand(attr_tokens: TokenStream, item_tokens: TokenStream) -> TokenStream {
    let mut meta = match parse_attr(attr_tokens) {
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
    let predict_out = if imp.trait_ty.is_none() {
        match lower_predict(&mut imp) {
            Ok(ts) => ts,
            Err(e) => return e,
        }
    } else {
        TokenStream::new()
    };
    if imp.trait_ty.is_none() {
        infer_meta(&imp, &mut meta);
    }
    let mut typed_msg_fn: Option<(proc_macro2::Ident, Vec<TokenStream>)> = None;
    // Inherent form without `#[on_step]`: the room has no pure step to export, so the symbol stays
    // free for a typed `#[predict_step]` (which exports its own `cyg_predict_step`).
    let export_room_step = imp.trait_ty.is_some()
        || imp.body_items.iter().any(|m| {
            matches!(m, venial::ImplMember::AssocFunction(f)
                if !(is_typed_step(f) && meta.input_ty.is_some())
                    && f.attributes.iter().any(|a| a.path.iter().map(|t| t.to_string()).collect::<String>().rsplit("::").next() == Some("on_step")))
        });
    let unified_out = if imp.trait_ty.is_none() {
        match lower_unified(&mut imp, &meta) {
            Ok((ts, f)) => {
                typed_msg_fn = f;
                Some(ts)
            }
            Err(e) => return e,
        }
    } else {
        None
    };
    let has_options_type = unified_out.is_some() || imp.body_items.iter().any(|m| {
        matches!(m, venial::ImplMember::AssocType(t) if t.name == "Options")
    });
    let item_out = if let Some(ts) = unified_out {
        ts
    } else if has_options_type {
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

    // Always register the client; with an explicit `server_msg` the schema goes out right away,
    // otherwise `schema_registry::announce` sends it lazily before the first `__bin` message.
    let join_server_schema_send = if let Some(server_ty) = &meta.server_msg_ty {
        quote! {
            engine_sdk::schema_registry::on_client_join(player_id);
            client.send_raw(
                "__server_schema",
                <#server_ty as engine_sdk::CygMessage>::schema_json().as_bytes(),
            );
            engine_sdk::schema_registry::mark_sent(player_id);
        }
    } else {
        quote! { engine_sdk::schema_registry::on_client_join(player_id); }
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

    let (typed_call, typed_args) = typed_msg_fn.unwrap_or_else(|| {
        (
            proc_macro2::Ident::new("on_message", proc_macro2::Span::call_site()),
            vec![quote! { &engine_sdk::RoomContext }, quote! { client }, quote! { __typed_msg }],
        )
    });
    let msg_dispatch = if let Some(msg_ty) = &meta.msg_ty {
        quote! {
            if !consumed {
                if let Some(__typed_msg) = <#msg_ty as engine_sdk::CygMessage>::decode_envelope_msg(msg_type, body) {
                    r.#typed_call(#(#typed_args),*);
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

    let (auto_sync_helpers, auto_sync_snapshot_expr, auto_sync_tick_expr, auto_sync_bind_expr) = if meta.manual_sync {
        (quote! {}, quote! {}, quote! {}, quote! {})
    } else {
        (
            quote! {
                struct __CygAutoSyncTag<'a, T: ?Sized>(std::cell::Cell<Option<&'a mut T>>);

                trait __CygAutoSyncSpecialized {
                    fn __cyg_snapshot(&self, ctx: &engine_sdk::RoomContext, client: engine_sdk::Client);
                    fn __cyg_sync(&self, ctx: &engine_sdk::RoomContext);
                    fn __cyg_bind(&self);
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
                    fn __cyg_bind(&self) {
                        if let Some(r) = self.0.take() {
                            engine_sdk::AutoSyncRoom::__cyg_bind_ids(r);
                        }
                    }
                }

                trait __CygAutoSyncFallback {
                    #[inline]
                    fn __cyg_snapshot(&self, _ctx: &engine_sdk::RoomContext, _client: engine_sdk::Client) {}
                    #[inline]
                    fn __cyg_sync(&self, _ctx: &engine_sdk::RoomContext) {}
                    #[inline]
                    fn __cyg_bind(&self) {}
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
            quote! {
                (&&__CygAutoSyncTag(std::cell::Cell::new(Some(r))))
                    .__cyg_bind();
            },
        )
    };

    let room_step_export = if export_room_step {
        quote! {
            /// Pure simulation step (also used by client-side prediction).
            #[unsafe(no_mangle)]
            pub extern "C" fn cyg_predict_step(tick: i32, dt: f32) {
                __cyg_with_room(|r| {
                    <#ty as engine_sdk::GameRoom>::on_step(r, &engine_sdk::RoomContext, tick, dt);
                });
            }
        }
    } else {
        quote! {}
    };

    quote! {
        #item_out
        #predict_out
        #meta_exports
        #auto_sync_helpers

        struct __CygRoomCell(std::cell::UnsafeCell<Option<#ty>>);
        unsafe impl Sync for __CygRoomCell {}

        static __CYG_ROOM_CELL: __CygRoomCell = __CygRoomCell(std::cell::UnsafeCell::new(None));

        fn __cyg_with_room<__CygR>(f: impl FnOnce(&mut #ty) -> __CygR) -> __CygR {
            let slot = unsafe { &mut *__CYG_ROOM_CELL.0.get() };
            if slot.is_none() {
                let r = slot.insert(Default::default());
                #auto_sync_bind_expr
            }
            f(slot.as_mut().unwrap())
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
            engine_sdk::numbering::reset();
            engine_sdk::schema_registry::reset();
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
                <#ty as engine_sdk::GameRoom>::on_step(r, &engine_sdk::RoomContext, tick, dt);
                <#ty as engine_sdk::GameRoom>::on_tick(r, &engine_sdk::RoomContext, tick, dt);
                engine_sdk::clock::tick_room_clock((dt as f64) * 1000.0, |timer_id| {
                    <#ty as engine_sdk::GameRoom>::on_timer(r, &engine_sdk::RoomContext, timer_id);
                });
                <#ty as engine_sdk::GameRoom>::auto_sync(r, &engine_sdk::RoomContext);
                #auto_sync_tick_expr
            });
        }

        #room_step_export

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
                match payload.split_first() {
                    // `[0x02][len][type][body]`: a named message.
                    Some((&engine_sdk::TAG_MESSAGE, _)) => {
                        if let Some(engine_sdk::Envelope::Message { msg_type, payload: body }) =
                            engine_sdk::decode_envelope(&payload)
                        {
                            let consumed = <#ty as engine_sdk::GameRoom>::plugins(r).is_some_and(|p| {
                                p.dispatch_message(&engine_sdk::RoomContext, client, msg_type, body)
                            });
                            #msg_dispatch
                        }
                    }
                    // `[0x0A][input bytes]`: a client input, any first byte of its own.
                    Some((&engine_sdk::TAG_INPUT, body)) => {
                        <#ty as engine_sdk::GameRoom>::on_input(r, &engine_sdk::RoomContext, client, body);
                    }
                    // Untagged bytes (server-side callers): handed over as they are.
                    _ => {
                        <#ty as engine_sdk::GameRoom>::on_input(r, &engine_sdk::RoomContext, client, &payload);
                    }
                }
            });
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn on_drop(player_id: i32) {
            engine_sdk::schema_registry::on_client_gone(player_id);
            engine_sdk::numbering::clear(player_id);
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
            engine_sdk::schema_registry::on_client_join(player_id);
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
            engine_sdk::schema_registry::on_client_gone(player_id);
            engine_sdk::numbering::clear(player_id);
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

    fn infer(imp: TokenStream, attr: TokenStream) -> RoomMetaAttr {
        let mut meta = parse_attr(attr).ok().expect("attr");
        let Item::Impl(imp) = venial::parse_item(imp).expect("impl") else { panic!("not impl") };
        infer_meta(&imp, &mut meta);
        meta
    }

    fn town() -> TokenStream {
        quote! {
            impl R {
                #[on_step] fn s(&mut self, _c: &RoomContext, c: Client, n: u32, i: &Cmd) {}
                #[on_message] fn m(&mut self, _c: &RoomContext, c: Client, m: ClientMsg) {}
                #[on_join] fn j(&mut self, _c: &RoomContext, c: Client, o: TownOptions) {}
            }
        }
    }

    #[test]
    fn infers_input_msg_options() {
        let m = infer(town(), quote! { max_clients = 16 });
        assert_eq!(m.input_ty.unwrap().to_string(), "Cmd");
        assert_eq!(m.msg_ty.unwrap().to_string(), "ClientMsg");
        assert_eq!(m.options_ty.unwrap().to_string(), "TownOptions");
        assert!(m.server_msg_ty.is_none());
    }

    #[test]
    fn explicit_key_wins() {
        let m = infer(town(), quote! { input = Other, msg = crate::M<A, B>, max_clients = 4 });
        assert_eq!(m.input_ty.unwrap().to_string(), "Other");
        assert_eq!(m.msg_ty.unwrap().to_string().replace(' ', ""), "crate::M<A,B>");
        assert_eq!(m.max_clients, Some(4));
    }

    #[test]
    fn raw_on_message_and_on_auth() {
        let imp = quote! {
            impl R {
                #[on_message] fn m(&mut self, _c: &RoomContext, c: Client, t: &str, p: &[u8]) {}
                #[on_auth] fn a(&mut self, _c: &RoomContext, c: Client, o: &Opts) -> Result<(), AuthError> { Ok(()) }
                #[on_step] fn s(&mut self, _c: &RoomContext, t: i32, dt: f32) {}
            }
        };
        let m = infer(imp, quote! {});
        assert!(m.msg_ty.is_none());
        assert!(m.input_ty.is_none());
        assert_eq!(m.options_ty.unwrap().to_string(), "Opts");
    }

    fn lower(imp: TokenStream, attr: TokenStream) -> Result<String, String> {
        let mut meta = parse_attr(attr).ok().expect("attr");
        let Item::Impl(mut imp) = venial::parse_item(imp).expect("impl") else { panic!("not impl") };
        infer_meta(&imp, &mut meta);
        lower_unified(&mut imp, &meta).map(|(t, _)| t.to_string()).map_err(|e| e.to_string())
    }

    #[test]
    fn context_and_tick_params_are_optional() {
        let out = lower(
            quote! { impl R {
                #[on_create] fn c(&mut self) {}
                #[on_tick] fn t(&mut self, dt: f32) {}
                #[on_step] fn s(&mut self, client: Client, number: u32, i: &Cmd) {}
                #[on_leave] fn l(&mut self, client: Client) {}
                #[on_message] fn m(&mut self, client: Client, m: ClientMsg) {}
            } },
            quote! {},
        )
        .expect("lowers");
        assert!(out.contains("self . c ()"), "{out}");
        assert!(out.contains("self . t (dt)"), "{out}");
        assert!(out.contains("self . s (client , __number , & input)"), "{out}");
        assert!(out.contains("self . l (client)"), "{out}");
    }

    #[test]
    fn number_stays_required_on_typed_step() {
        let err = lower(
            quote! { impl R { #[on_step] fn s(&mut self, client: Client, i: &Cmd) {} } },
            quote! {},
        )
        .unwrap_err();
        assert!(err.contains("compile_error") && err.contains("number"), "{err}");
    }

    #[test]
    fn bad_param_combinations_are_compile_errors() {
        for imp in [
            quote! { impl R { #[on_join] fn j(&mut self, o: Opts) {} } },
            quote! { impl R { #[on_leave] fn l(&mut self, client: Client, a: bool, b: bool) {} } },
            quote! { impl R { #[on_tick] fn t(&mut self, dt: f32, tick: i32) {} } },
            quote! { impl R { #[on_create] fn c(&mut self, x: u8) {} } },
        ] {
            let err = lower(imp, quote! {}).unwrap_err();
            assert!(err.contains("compile_error"), "{err}");
        }
    }
}
