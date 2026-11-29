//! `Room` WebSocket session pump + `O(changes)` change-batch event dispatch.

use std::cell::RefCell;
use std::rc::Rc;

use cyg_client::changes::{
    CHANGE_ARRAY_ENTRY, CHANGE_ARRAY_LEN, CHANGE_FIELD, CHANGE_GONE, CHANGE_MAP_ENTRY, CHANGE_NEW,
    CHANGE_ROOT, NodeKind,
};
use cyg_client::interpolation::FieldRule;
use cyg_client::session::{Action, ReconnectPolicy};
use cyg_client::{ClientEvent, ClientState, DriftStatus};
use rustc_hash::FxHashMap;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{BinaryType, CloseEvent, MessageEvent, WebSocket};

use crate::msg::{EnumVariant, build_input_object, build_msg_object, decode_variant, parse_schema};
use crate::state::{EntityView, Prediction, RoomState, StepTarget, WasmStep};
use crate::{now_ms, now_u64};

pub(crate) struct RoomInner {
    pub room_id: String,
    pub session_id: String,
    pub target_ws_url: String,
    pub core: ClientState,
    pub ws: Option<WebSocket>,
    pub left: bool,
    pub msg_handlers: FxHashMap<String, js_sys::Function>,
    pub enum_listeners: Rc<Vec<js_sys::Function>>,
    pub msg_schema: Rc<Vec<EnumVariant>>,
    pub input_schema: Vec<EnumVariant>,
    pub input_obj: Option<JsValue>,
    pub any_event_listeners: Rc<Vec<js_sys::Function>>,
    pub drop_listeners: Rc<Vec<js_sys::Function>>,
    pub reconnect_listeners: Rc<Vec<js_sys::Function>>,
    pub leave_listeners: Rc<Vec<js_sys::Function>>,
    pub ack_listeners: Rc<Vec<js_sys::Function>>,
    pub timed_state_listeners: Rc<Vec<js_sys::Function>>,
    pub state_listeners: Rc<Vec<js_sys::Function>>,
    pub add_listeners: Rc<Vec<js_sys::Function>>,
    pub remove_listeners: Rc<Vec<js_sys::Function>>,
    pub field_listeners: FxHashMap<(i32, String), Rc<Vec<js_sys::Function>>>,
    pub pred_scratch: Vec<f32>,
    pub pings: FxHashMap<u32, (f64, js_sys::Function)>,
    pub next_nonce: u32,
    pub pending_join: Option<(js_sys::Function, js_sys::Function)>,
    pub last_auth_error: Option<(i32, String)>,
    pub timer_handle: Option<JsValue>,
    pub _closures: Vec<JsValue>,
}

fn clear_timer(inner: &mut RoomInner) {
    if let Some(handle) = inner.timer_handle.take() {
        let global = js_sys::global();
        if let Ok(clear_fn) = js_sys::Reflect::get(&global, &"clearTimeout".into())
            && let Ok(f) = clear_fn.dyn_into::<js_sys::Function>()
        {
            let _ = f.call1(&global, &handle);
        }
    }
}

#[wasm_bindgen]
pub struct Room {
    inner: Rc<RefCell<RoomInner>>,
}

#[wasm_bindgen]
impl Room {
    #[wasm_bindgen(getter, js_name = roomId)]
    pub fn room_id(&self) -> String {
        self.inner.borrow().room_id.clone()
    }

    #[wasm_bindgen(getter, js_name = sessionId)]
    pub fn session_id(&self) -> String {
        self.inner.borrow().session_id.clone()
    }

    #[wasm_bindgen(getter, js_name = reconnectionToken)]
    pub fn reconnection_token(&self) -> String {
        self.inner.borrow().target_ws_url.clone()
    }

    #[wasm_bindgen(getter, js_name = serverTime)]
    pub fn server_time(&self) -> Option<f64> {
        self.inner.borrow_mut().core.server_time(now_ms())
    }

    #[wasm_bindgen(getter, js_name = clockRoundTrip)]
    pub fn clock_round_trip(&self) -> Option<f64> {
        self.inner.borrow().core.clock_round_trip()
    }

    #[wasm_bindgen(getter, js_name = stateTime)]
    pub fn state_time(&self) -> JsValue {
        let Some((tick, server_time)) = self.inner.borrow().core.state_time() else {
            return JsValue::UNDEFINED;
        };
        let obj = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&obj, &"tick".into(), &JsValue::from(tick));
        let _ = js_sys::Reflect::set(&obj, &"serverTime".into(), &JsValue::from_f64(server_time));
        obj.into()
    }

    #[wasm_bindgen(getter)]
    pub fn state(&self) -> RoomState {
        RoomState {
            inner: Rc::clone(&self.inner),
        }
    }

    #[wasm_bindgen(getter, js_name = renderTime)]
    pub fn render_time(&self) -> Option<f64> {
        self.inner.borrow_mut().core.render_time(now_ms())
    }

    #[wasm_bindgen(getter)]
    pub fn msg(&self) -> JsValue {
        build_msg_object(&self.inner)
    }

    #[wasm_bindgen(getter)]
    pub fn input(&self) -> JsValue {
        if let Some(obj) = &self.inner.borrow().input_obj {
            return obj.clone();
        }
        let obj = build_input_object(&self.inner);
        self.inner.borrow_mut().input_obj = Some(obj.clone());
        obj
    }

    #[wasm_bindgen(js_name = onEnum)]
    pub fn on_enum(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().enum_listeners).push(cb);
    }

    pub fn interpolate(&self, field: &str, delay_ms: Option<f64>, curved: Option<bool>) {
        let mut b = self.inner.borrow_mut();
        b.core.interpolate(field, FieldRule::default());
        if let Some(delay) = delay_ms {
            b.core.set_interpolation(delay, delay);
        }
        if let Some(c) = curved {
            b.core.set_curved_interpolation(c);
        }
    }

    pub fn sample(&self, entity_id: i32, field: &str, time: Option<f64>) -> Option<f32> {
        let mut b = self.inner.borrow_mut();
        let t = time.or_else(|| b.core.render_time(now_ms()))?;
        b.core.sample_f32(entity_id, field, t)
    }

    pub fn predict(
        &self,
        entity_id: i32,
        fields: Vec<String>,
        step_fn: js_sys::Function,
    ) -> Prediction {
        let rules = fields
            .into_iter()
            .map(|f| (f.into(), FieldRule::default()))
            .collect();
        self.inner.borrow_mut().core.predict(entity_id, rules);
        Prediction {
            entity_id,
            target: StepTarget::Js(step_fn),
            inner: Rc::clone(&self.inner),
        }
    }

    #[wasm_bindgen(js_name = predictWasm)]
    pub async fn predict_wasm(
        &self,
        entity_id: i32,
        arg2: JsValue,
        arg3: Option<JsValue>,
    ) -> Result<Prediction, JsValue> {
        let (explicit_fields, wasm_source) = if js_sys::Array::is_array(&arg2) {
            let arr: js_sys::Array = arg2.unchecked_into();
            let mut fields = Vec::with_capacity(arr.length() as usize);
            for v in arr.iter() {
                if let Some(s) = v.as_string() {
                    fields.push(s);
                }
            }
            let src = arg3.ok_or_else(|| JsValue::from_str("predictWasm: missing wasm source"))?;
            (Some(fields), src)
        } else {
            let opts_fields = if let Some(opts) = &arg3
                && opts.is_object()
                && let Ok(fval) = js_sys::Reflect::get(opts, &"fields".into())
                && js_sys::Array::is_array(&fval)
            {
                let arr: js_sys::Array = fval.unchecked_into();
                let mut fields = Vec::with_capacity(arr.length() as usize);
                for v in arr.iter() {
                    if let Some(s) = v.as_string() {
                        fields.push(s);
                    }
                }
                Some(fields)
            } else {
                None
            };
            (opts_fields, arg2)
        };

        let instance = if wasm_source.is_instance_of::<js_sys::WebAssembly::Instance>() {
            wasm_source
        } else if wasm_source.is_instance_of::<js_sys::WebAssembly::Module>() {
            let module: js_sys::WebAssembly::Module = wasm_source.unchecked_into();
            let imports = js_sys::Object::new();
            JsFuture::from(js_sys::WebAssembly::instantiate_module(&module, &imports)).await?
        } else {
            let bytes = if let Some(url) = wasm_source.as_string() {
                let global = js_sys::global();
                let fetch_fn: js_sys::Function =
                    js_sys::Reflect::get(&global, &"fetch".into())?.dyn_into()?;
                let resp_val = JsFuture::from(
                    fetch_fn
                        .call1(&global, &JsValue::from_str(&url))?
                        .dyn_into::<js_sys::Promise>()?,
                )
                .await?;
                let resp: web_sys::Response = resp_val.dyn_into()?;
                if !resp.ok() {
                    return Err(JsValue::from_str(&format!(
                        "failed to fetch predict wasm ({})",
                        resp.status()
                    )));
                }
                JsFuture::from(resp.array_buffer()?).await?
            } else {
                wasm_source
            };
            let result = JsFuture::from(js_sys::WebAssembly::instantiate_buffer(
                &js_sys::Uint8Array::new(&bytes).to_vec(),
                &js_sys::Object::new(),
            ))
            .await?;
            js_sys::Reflect::get(&result, &"instance".into())?
        };

        let wasm = WasmStep::from_instance(&instance)?;
        let fields = match explicit_fields {
            Some(f) if !f.is_empty() => f,
            _ => WasmStep::read_fields(&instance)?.ok_or_else(|| {
                JsValue::from_str("predictWasm requires cyg_fields() export or options.fields")
            })?,
        };
        let rules = fields
            .into_iter()
            .map(|f| (f.into(), FieldRule::default()))
            .collect();
        self.inner.borrow_mut().core.predict(entity_id, rules);
        Ok(Prediction {
            entity_id,
            target: StepTarget::Wasm(wasm),
            inner: Rc::clone(&self.inner),
        })
    }

    #[wasm_bindgen(js_name = tickSpawns)]
    pub fn tick_spawns(&self, dt_sec: f32) {
        self.inner.borrow_mut().core.tick_spawns(now_ms(), dt_sec);
    }

    #[wasm_bindgen(js_name = tickPredictedEvents)]
    pub fn tick_predicted_events(&self) {
        self.inner.borrow_mut().core.tick_predicted_events(now_ms());
    }

    #[wasm_bindgen(js_name = driftStatus)]
    pub fn drift_status(&self, tolerance: Option<f32>) -> String {
        match self.inner.borrow().core.drift_status(tolerance) {
            DriftStatus::Matched => "matched".to_owned(),
            DriftStatus::Jitter => "jitter".to_owned(),
            DriftStatus::Diverging => "diverging".to_owned(),
        }
    }

    #[wasm_bindgen(js_name = onStateChange)]
    pub fn on_state_change(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().state_listeners).push(cb);
    }

    #[wasm_bindgen(js_name = onTimedState)]
    pub fn on_timed_state(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().timed_state_listeners).push(cb);
    }

    #[wasm_bindgen(js_name = onMessage)]
    pub fn on_message(&self, kind: String, cb: js_sys::Function) {
        self.inner.borrow_mut().msg_handlers.insert(kind, cb);
    }

    #[wasm_bindgen(js_name = onEvent)]
    pub fn on_event(&self, name: String, cb: js_sys::Function) {
        self.inner.borrow_mut().msg_handlers.insert(name, cb);
    }

    #[wasm_bindgen(js_name = onAnyEvent)]
    pub fn on_any_event(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().any_event_listeners).push(cb);
    }

    /// Register `cb` for connection-lost events; the returned function unsubscribes it.
    #[wasm_bindgen(js_name = onDrop)]
    pub fn on_drop(&self, cb: js_sys::Function) -> js_sys::Function {
        self.subscribe(cb, |i| &mut i.drop_listeners)
    }

    /// Register `cb` for reconnect events; the returned function unsubscribes it.
    #[wasm_bindgen(js_name = onReconnect)]
    pub fn on_reconnect(&self, cb: js_sys::Function) -> js_sys::Function {
        self.subscribe(cb, |i| &mut i.reconnect_listeners)
    }

    /// Register `cb` for the final leave (close code); the returned function unsubscribes it.
    #[wasm_bindgen(js_name = onLeave)]
    pub fn on_leave(&self, cb: js_sys::Function) -> js_sys::Function {
        self.subscribe(cb, |i| &mut i.leave_listeners)
    }

    #[wasm_bindgen(js_name = onCommandAck)]
    pub fn on_command_ack(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().ack_listeners).push(cb);
    }

    pub fn send(&self, kind: &str, data: JsValue) {
        let bytes = if let Some(s) = data.as_string() {
            s.into_bytes()
        } else if data.is_instance_of::<js_sys::Uint8Array>() {
            js_sys::Uint8Array::from(data).to_vec()
        } else if let Ok(json) = js_sys::JSON::stringify(&data) {
            json.as_string().unwrap_or_default().into_bytes()
        } else {
            Vec::new()
        };
        let mut inner = self.inner.borrow_mut();
        let frame = inner.core.encode_message(kind, &bytes);
        if !inner.core.session.hold(&frame)
            && let Some(ws) = &inner.ws
        {
            let _ = ws.send_with_u8_array(&frame);
        }
    }

    #[wasm_bindgen(js_name = sendEnum)]
    pub fn send_enum(&self, data: &[u8]) {
        let mut inner = self.inner.borrow_mut();
        let frame = inner.core.encode_message("__bin", data);
        if !inner.core.session.hold(&frame)
            && let Some(ws) = &inner.ws
        {
            let _ = ws.send_with_u8_array(&frame);
        }
    }

    #[wasm_bindgen(js_name = sendCommand)]
    pub fn send_command(&self, data: &[u8]) -> Option<u32> {
        let mut inner = self.inner.borrow_mut();
        if inner.core.session.is_holding() {
            return None;
        }
        let frame = inner.core.command(data)?;
        let ws = inner.ws.as_ref()?;
        if ws.ready_state() != WebSocket::OPEN {
            return None;
        }
        let _ = ws.send_with_u8_array(&frame);
        Some(inner.core.last_command())
    }

    pub fn ping(&self, cb: js_sys::Function) {
        let mut inner = self.inner.borrow_mut();
        inner.next_nonce = inner.next_nonce.wrapping_add(1);
        let nonce = inner.next_nonce;
        inner.pings.insert(nonce, (now_ms(), cb));
        let frame = inner.core.encode_ping(nonce);
        if let Some(ws) = &inner.ws {
            let _ = ws.send_with_u8_array(&frame);
        }
    }

    pub fn leave(&self, consented: Option<bool>) {
        let consented = consented.unwrap_or(true);
        {
            let mut inner = self.inner.borrow_mut();
            if inner.left {
                return;
            }
            inner.left = true;
            if consented {
                let frame = inner.core.encode_leave();
                if let Some(ws) = &inner.ws {
                    let _ = ws.send_with_u8_array(&frame);
                }
            }
            clear_timer(&mut inner);
            inner.core.session.leave(consented);
        }
        Self::run_session(&self.inner);
    }

    pub async fn reconnect(&self) -> Result<(), JsValue> {
        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            let mut inner = self.inner.borrow_mut();
            if !inner.core.session_reconnect(now_u64()) {
                let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("the room was left"));
                return;
            }
            inner.pending_join = Some((resolve, reject));
        });
        Self::run_session(&self.inner);
        JsFuture::from(promise).await.map(|_| ())
    }
}

impl Room {
    pub(crate) async fn connect(room_id: String, ws_url: String) -> Result<Self, JsValue> {
        Self::connect_with(room_id, ws_url, |_| {}).await
    }

    pub(crate) async fn connect_with(
        room_id: String,
        ws_url: String,
        setup: impl FnOnce(&Self),
    ) -> Result<Self, JsValue> {
        let mut core = ClientState::default();
        core.track_changes();
        core.session.start(ReconnectPolicy::default(), true, now_u64());

        let inner = Rc::new(RefCell::new(RoomInner {
            room_id,
            session_id: String::new(),
            target_ws_url: ws_url,
            core,
            ws: None,
            left: false,
            msg_handlers: FxHashMap::default(),
            enum_listeners: Rc::new(Vec::new()),
            msg_schema: Rc::new(Vec::new()),
            input_schema: Vec::new(),
            input_obj: None,
            any_event_listeners: Rc::new(Vec::new()),
            drop_listeners: Rc::new(Vec::new()),
            reconnect_listeners: Rc::new(Vec::new()),
            leave_listeners: Rc::new(Vec::new()),
            ack_listeners: Rc::new(Vec::new()),
            timed_state_listeners: Rc::new(Vec::new()),
            state_listeners: Rc::new(Vec::new()),
            add_listeners: Rc::new(Vec::new()),
            remove_listeners: Rc::new(Vec::new()),
            field_listeners: FxHashMap::default(),
            pred_scratch: Vec::new(),
            pings: FxHashMap::default(),
            next_nonce: 0,
            pending_join: None,
            last_auth_error: None,
            timer_handle: None,
            _closures: Vec::new(),
        }));

        let room = Self {
            inner: Rc::clone(&inner),
        };
        setup(&room);

        let promise = js_sys::Promise::new(&mut |resolve, reject| {
            inner.borrow_mut().pending_join = Some((resolve, reject));
        });
        Self::open_socket(&inner);
        Self::run_session(&inner);
        JsFuture::from(promise).await?;
        Ok(room)
    }

    fn open_socket(inner: &Rc<RefCell<RoomInner>>) {
        let url = inner.borrow().target_ws_url.clone();
        let ws = match WebSocket::new(&url) {
            Ok(ws) => ws,
            Err(err) => {
                let mut borrow = inner.borrow_mut();
                borrow.core.session.closed(1006, now_u64());
                if let Some((_resolve, reject)) = borrow.pending_join.take() {
                    let msg = format!("WebSocket::new({url}) failed: {:?}", err);
                    let _ = reject.call1(&JsValue::NULL, &js_sys::Error::new(&msg));
                }
                return;
            }
        };
        ws.set_binary_type(BinaryType::Arraybuffer);

        let weak_msg = Rc::downgrade(inner);
        let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let Some(cell) = weak_msg.upgrade() else {
                return;
            };
            let data = ev.data();
            let bytes = if let Some(ab) = data.dyn_ref::<js_sys::ArrayBuffer>() {
                js_sys::Uint8Array::new(ab).to_vec()
            } else if let Some(u8arr) = data.dyn_ref::<js_sys::Uint8Array>() {
                u8arr.to_vec()
            } else {
                return;
            };
            Self::handle_packet(&cell, &bytes);
        });
        ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));

        let weak_close = Rc::downgrade(inner);
        let onclose = Closure::<dyn FnMut(CloseEvent)>::new(move |ev: CloseEvent| {
            let Some(cell) = weak_close.upgrade() else {
                return;
            };
            cell.borrow_mut()
                .core
                .session
                .closed(u32::from(ev.code()), now_u64());
            Self::run_session(&cell);
        });
        ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));

        let weak_err = Rc::downgrade(inner);
        let onerror = Closure::<dyn FnMut(JsValue)>::new(move |_ev: JsValue| {
            let Some(cell) = weak_err.upgrade() else {
                return;
            };
            cell.borrow_mut().core.session.closed(1006, now_u64());
            Self::run_session(&cell);
        });
        ws.set_onerror(Some(onerror.as_ref().unchecked_ref()));

        let mut borrow = inner.borrow_mut();
        borrow._closures.push(onmessage.into_js_value());
        borrow._closures.push(onclose.into_js_value());
        borrow._closures.push(onerror.into_js_value());
        borrow.ws = Some(ws);
    }

    fn handle_packet(inner: &Rc<RefCell<RoomInner>>, bytes: &[u8]) {
        {
            let mut b = inner.borrow_mut();
            b.core.set_time(now_ms());
            b.core.feed_packet(bytes);
        }
        loop {
            let ev = inner.borrow_mut().core.pop_event();
            let Some(ev) = ev else { break };
            match ev {
                ClientEvent::Joined { player_id } => {
                    let mut b = inner.borrow_mut();
                    b.session_id = player_id.to_string();
                    b.last_auth_error = None;
                }
                ClientEvent::AuthError { code, message } => {
                    inner.borrow_mut().last_auth_error = Some((code, message));
                }
                ClientEvent::SchemaReady | ClientEvent::StateUpdated | ClientEvent::SyncEnd => {
                    Self::dispatch_changes(inner);
                }
                ClientEvent::EntityRemoved(id) => {
                    let rm_cbs = Rc::clone(&inner.borrow().remove_listeners);
                    for cb in rm_cbs.iter() {
                        let _ = cb.call2(&JsValue::NULL, &JsValue::NULL, &JsValue::from(id));
                    }
                }
                ClientEvent::Pong { nonce } => {
                    let hit = inner.borrow_mut().pings.remove(&nonce);
                    if let Some((sent, cb)) = hit {
                        let _ = cb.call1(&JsValue::NULL, &JsValue::from_f64(now_ms() - sent));
                    }
                }
                ClientEvent::Timed {
                    server_ms,
                    input_seq,
                    payload,
                } => {
                    let cbs = Rc::clone(&inner.borrow().timed_state_listeners);
                    if !cbs.is_empty() {
                        let arr = js_sys::Uint8Array::from(payload.as_slice());
                        for cb in cbs.iter() {
                            let _ = cb.call3(
                                &JsValue::NULL,
                                &arr,
                                &JsValue::from(server_ms),
                                &JsValue::from(input_seq),
                            );
                        }
                    }
                }
                ClientEvent::Message { kind, payload } => {
                    if kind == "__bin_schema" {
                        let text = String::from_utf8_lossy(&payload);
                        if let Some(variants) = parse_schema(&text) {
                            inner.borrow_mut().msg_schema = Rc::new(variants);
                        }
                        continue;
                    }
                    if kind == "__input_schema" {
                        let text = String::from_utf8_lossy(&payload);
                        if let Some(variants) = parse_schema(&text) {
                            let mut b = inner.borrow_mut();
                            b.input_schema = variants;
                            b.input_obj = None;
                        }
                        continue;
                    }
                    if kind == "__bin" {
                        let (cb, enum_cbs, variants) = {
                            let b = inner.borrow();
                            (
                                b.msg_handlers.get("__bin").cloned(),
                                Rc::clone(&b.enum_listeners),
                                Rc::clone(&b.msg_schema),
                            )
                        };
                        if !enum_cbs.is_empty()
                            && let Some(decoded) = decode_variant(&variants, &payload)
                        {
                            for l in enum_cbs.iter() {
                                let _ = l.call1(&JsValue::NULL, &decoded);
                            }
                        }
                        if let Some(cb) = cb {
                            let raw = js_sys::Uint8Array::from(payload.as_slice());
                            let _ = cb.call1(&JsValue::NULL, &raw.into());
                        }
                        continue;
                    }
                    let text = String::from_utf8_lossy(&payload);
                    let decoded = js_sys::JSON::parse(&text)
                        .unwrap_or_else(|_| JsValue::from_str(&text));
                    let (cb, any_cbs) = {
                        let b = inner.borrow();
                        (
                            b.msg_handlers.get(&kind).cloned(),
                            Rc::clone(&b.any_event_listeners),
                        )
                    };
                    if !any_cbs.is_empty() {
                        let obj = js_sys::Object::new();
                        let _ = js_sys::Reflect::set(&obj, &"type".into(), &kind.clone().into());
                        if let Some(src) = decoded.dyn_ref::<js_sys::Object>()
                            && !decoded.is_null()
                        {
                            let _ = js_sys::Object::assign(&obj, src);
                        } else {
                            let _ = js_sys::Reflect::set(&obj, &"value".into(), &decoded);
                        }
                        for l in any_cbs.iter() {
                            let _ = l.call1(&JsValue::NULL, &obj);
                        }
                    }
                    if let Some(cb) = cb {
                        let _ = cb.call1(&JsValue::NULL, &decoded);
                    }
                }
                _ => {}
            }
        }
        Self::run_session(inner);
    }

    /// Apply only the fields/entities that actually changed (`O(changes)`).
    fn dispatch_changes(inner: &Rc<RefCell<RoomInner>>) {
        let batch = inner.borrow_mut().core.take_changes();
        let (add_cbs, rm_cbs, state_cbs) = {
            let b = inner.borrow();
            (
                Rc::clone(&b.add_listeners),
                Rc::clone(&b.remove_listeners),
                Rc::clone(&b.state_listeners),
            )
        };

        if let Some(buf) = batch {
            let mut cur = buf.as_slice();
            if cur.len() >= 4 {
                let count = u32::from_le_bytes([cur[0], cur[1], cur[2], cur[3]]);
                cur = &cur[4..];
                for _ in 0..count {
                    let Some(&op) = cur.first() else { break };
                    cur = &cur[1..];
                    match op {
                        CHANGE_GONE => {
                            let Some(id) = read_i32(&mut cur) else { break };
                            for cb in rm_cbs.iter() {
                                let _ = cb.call2(&JsValue::NULL, &JsValue::NULL, &JsValue::from(id));
                            }
                        }
                        CHANGE_NEW => {
                            let Some(id) = read_i32(&mut cur) else { break };
                            let Some(&kind) = cur.first() else { break };
                            cur = &cur[1..];
                            if kind == NodeKind::Entity as u8 {
                                for cb in add_cbs.iter() {
                                    let view = EntityView {
                                        id,
                                        inner: Rc::clone(inner),
                                    };
                                    let _ = cb.call2(
                                        &JsValue::NULL,
                                        &JsValue::from(view),
                                        &JsValue::from(id),
                                    );
                                }
                            }
                        }
                        CHANGE_ARRAY_LEN => {
                            let _ = read_i32(&mut cur);
                            let _ = read_u32(&mut cur);
                        }
                        CHANGE_FIELD => {
                            let Some(id) = read_i32(&mut cur) else { break };
                            let Some(name) = read_str(&mut cur) else { break };
                            let Some(val) = read_js_value(&mut cur) else { break };
                            let cbs = {
                                let b = inner.borrow();
                                if b.field_listeners.is_empty() {
                                    None
                                } else {
                                    b.field_listeners.get(&(id, name.to_owned())).cloned()
                                }
                            };
                            if let Some(cbs) = cbs {
                                for cb in cbs.iter() {
                                    let _ = cb.call1(&JsValue::NULL, &val);
                                }
                            }
                        }
                        CHANGE_MAP_ENTRY => {
                            let _ = read_i32(&mut cur);
                            let _ = read_str(&mut cur);
                            let _ = read_js_value(&mut cur);
                        }
                        CHANGE_ARRAY_ENTRY => {
                            let _ = read_i32(&mut cur);
                            let _ = read_u32(&mut cur);
                            let _ = read_js_value(&mut cur);
                        }
                        CHANGE_ROOT => {
                            let _ = read_i32(&mut cur);
                        }
                        _ => break,
                    }
                }
            }
        }

        if !state_cbs.is_empty() {
            let st = JsValue::from(RoomState {
                inner: Rc::clone(inner),
            });
            for cb in state_cbs.iter() {
                let _ = cb.call1(&JsValue::NULL, &st);
            }
        }
    }

    fn run_session(inner: &Rc<RefCell<RoomInner>>) {
        loop {
            let action = inner.borrow_mut().core.session.pop_action();
            let Some(action) = action else { break };
            match action {
                Action::Open => Self::open_socket(inner),
                Action::Abandon => {
                    if let Some(ws) = inner.borrow_mut().ws.take() {
                        let _ = ws.close();
                    }
                }
                Action::Close { consented } => {
                    if let Some(ws) = inner.borrow_mut().ws.take() {
                        if consented {
                            let _ = ws.close_with_code(1000);
                        } else {
                            let _ = ws.close();
                        }
                    }
                }
                Action::Ping => {
                    let frame = inner.borrow_mut().core.encode_ping(0);
                    if let Some(ws) = &inner.borrow().ws {
                        let _ = ws.send_with_u8_array(&frame);
                    }
                }
                Action::Send(frame) => {
                    if let Some(ws) = &inner.borrow().ws {
                        let _ = ws.send_with_u8_array(&frame);
                    }
                }
                Action::Joined => {
                    if let Some((resolve, _)) = inner.borrow_mut().pending_join.take() {
                        let _ = resolve.call1(&JsValue::NULL, &JsValue::TRUE);
                    }
                }
                Action::Reconnected => {
                    if let Some((resolve, _)) = inner.borrow_mut().pending_join.take() {
                        let _ = resolve.call1(&JsValue::NULL, &JsValue::TRUE);
                    }
                    let cbs = Rc::clone(&inner.borrow().reconnect_listeners);
                    for cb in cbs.iter() {
                        let _ = cb.call0(&JsValue::NULL);
                    }
                }
                Action::Dropped { code } => {
                    let cbs = Rc::clone(&inner.borrow().drop_listeners);
                    for cb in cbs.iter() {
                        let _ = cb.call1(&JsValue::NULL, &JsValue::from(code));
                    }
                }
                Action::AttemptFailed { code } => {
                    let auth_err = inner.borrow_mut().last_auth_error.take();
                    if let Some((_, reject)) = inner.borrow_mut().pending_join.take() {
                        if let Some((auth_code, message)) = auth_err {
                            let err = js_sys::Error::new(&message);
                            let _ = js_sys::Reflect::set(
                                &err,
                                &JsValue::from_str("code"),
                                &JsValue::from(auth_code),
                            );
                            let _ = reject.call1(&JsValue::NULL, &err);
                        } else {
                            let err = js_sys::Error::new(&format!("join failed ({code})"));
                            let _ = js_sys::Reflect::set(
                                &err,
                                &JsValue::from_str("code"),
                                &JsValue::from(code),
                            );
                            let _ = reject.call1(&JsValue::NULL, &err);
                        }
                    }
                }
                Action::Left { code } => {
                    if let Some((_, reject)) = inner.borrow_mut().pending_join.take() {
                        let _ = reject.call1(
                            &JsValue::NULL,
                            &JsValue::from_str(&format!("closed ({code})")),
                        );
                    }
                    let cbs = Rc::clone(&inner.borrow().leave_listeners);
                    for cb in cbs.iter() {
                        let _ = cb.call1(&JsValue::NULL, &JsValue::from(code));
                    }
                }
            }
        }
        let deadline = {
            let mut b = inner.borrow_mut();
            clear_timer(&mut b);
            if b.left {
                None
            } else {
                b.core.session.deadline()
            }
        };
        if let Some(deadline) = deadline {
            let delay = deadline.saturating_sub(now_u64()).max(10) as i32;
            let weak_tick = Rc::downgrade(inner);
            let cb = Closure::once(move || {
                let Some(cell) = weak_tick.upgrade() else {
                    return;
                };
                cell.borrow_mut().core.session_tick(now_u64());
                Self::run_session(&cell);
            });
            let global = js_sys::global();
            if let Ok(set_timeout) = js_sys::Reflect::get(&global, &"setTimeout".into())
                && let Ok(f) = set_timeout.dyn_into::<js_sys::Function>()
                && let Ok(handle) = f.call2(&global, cb.as_ref().unchecked_ref(), &JsValue::from(delay))
            {
                inner.borrow_mut().timer_handle = Some(handle);
            }
            cb.forget();
        }
    }
}

#[inline]
fn read_i32(cur: &mut &[u8]) -> Option<i32> {
    let b: [u8; 4] = cur.get(..4)?.try_into().ok()?;
    *cur = &cur[4..];
    Some(i32::from_le_bytes(b))
}

#[inline]
fn read_u32(cur: &mut &[u8]) -> Option<u32> {
    let b: [u8; 4] = cur.get(..4)?.try_into().ok()?;
    *cur = &cur[4..];
    Some(u32::from_le_bytes(b))
}

#[inline]
fn read_str<'a>(cur: &mut &'a [u8]) -> Option<&'a str> {
    let len = u16::from_le_bytes(cur.get(..2)?.try_into().ok()?) as usize;
    *cur = &cur[2..];
    let s = std::str::from_utf8(cur.get(..len)?).ok()?;
    *cur = &cur[len..];
    Some(s)
}

fn read_js_value(cur: &mut &[u8]) -> Option<JsValue> {
    let &kind = cur.first()?;
    *cur = &cur[1..];
    match kind {
        0 => Some(JsValue::UNDEFINED),
        1 => read_i32(cur).map(JsValue::from),
        2 => {
            let b: [u8; 4] = cur.get(..4)?.try_into().ok()?;
            *cur = &cur[4..];
            Some(JsValue::from_f64(f64::from(f32::from_le_bytes(b))))
        }
        3 => {
            let &b = cur.first()?;
            *cur = &cur[1..];
            Some(JsValue::from(b != 0))
        }
        4 => read_str(cur).map(JsValue::from_str),
        5 => read_i32(cur).map(JsValue::from),
        6 => {
            let b: [u8; 8] = cur.get(..8)?.try_into().ok()?;
            *cur = &cur[8..];
            Some(JsValue::from_f64(i64::from_le_bytes(b) as f64))
        }
        7 => {
            let b: [u8; 8] = cur.get(..8)?.try_into().ok()?;
            *cur = &cur[8..];
            Some(JsValue::from_f64(u64::from_le_bytes(b) as f64))
        }
        8 => {
            let b: [u8; 8] = cur.get(..8)?.try_into().ok()?;
            *cur = &cur[8..];
            Some(JsValue::from_f64(f64::from_le_bytes(b)))
        }
        9 => {
            let bx: [u8; 4] = cur.get(..4)?.try_into().ok()?;
            let by: [u8; 4] = cur.get(4..8)?.try_into().ok()?;
            *cur = &cur[8..];
            let obj = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&obj, &"x".into(), &JsValue::from_f64(f64::from(f32::from_le_bytes(bx))));
            let _ = js_sys::Reflect::set(&obj, &"y".into(), &JsValue::from_f64(f64::from(f32::from_le_bytes(by))));
            Some(obj.into())
        }
        10 => {
            let bx: [u8; 4] = cur.get(..4)?.try_into().ok()?;
            let by: [u8; 4] = cur.get(4..8)?.try_into().ok()?;
            let bz: [u8; 4] = cur.get(8..12)?.try_into().ok()?;
            *cur = &cur[12..];
            let obj = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&obj, &"x".into(), &JsValue::from_f64(f64::from(f32::from_le_bytes(bx))));
            let _ = js_sys::Reflect::set(&obj, &"y".into(), &JsValue::from_f64(f64::from(f32::from_le_bytes(by))));
            let _ = js_sys::Reflect::set(&obj, &"z".into(), &JsValue::from_f64(f64::from(f32::from_le_bytes(bz))));
            Some(obj.into())
        }
        _ => None,
    }
}

impl Room {
    /// Push `cb` onto the listener list picked by `pick` and return an unsubscribe function.
    fn subscribe(
        &self,
        cb: js_sys::Function,
        pick: fn(&mut RoomInner) -> &mut Rc<Vec<js_sys::Function>>,
    ) -> js_sys::Function {
        Rc::make_mut(pick(&mut self.inner.borrow_mut())).push(cb.clone());
        let weak = Rc::downgrade(&self.inner);
        let off = Closure::<dyn FnMut()>::new(move || {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let mut inner = inner.borrow_mut();
            let list = Rc::make_mut(pick(&mut inner));
            if let Some(pos) = list.iter().position(|f| f == &cb) {
                list.remove(pos);
            }
        });
        off.into_js_value().unchecked_into()
    }
}
