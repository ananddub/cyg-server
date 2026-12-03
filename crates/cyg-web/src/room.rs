//! `Room` WebSocket session pump + `O(changes)` change-batch event dispatch.

use cyg_wire::Reader;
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

use crate::link::{Link, RtcLink, RtcSetup, TransportMode};

use crate::rules::{opt, parse_rules, rule_for, to_u64, vec3};
use crate::msg::{EnumVariant, build_input_object, build_msg_object, decode_variant, parse_event_json, parse_schema};
use crate::state::{EntityView, Prediction, RoomState, StepTarget, WasmStep};
use crate::{now_ms, now_u64};

/// How long WebRTC may take to set up before `auto` falls back to the WebSocket.
const RTC_SETUP_MS: i32 = 4000;

pub(crate) struct RoomInner {
    /// Reused for outgoing `Uint8Array` payloads so `send` does not allocate per call.
    pub send_scratch: Vec<u8>,
    pub room_id: String,
    pub session_id: String,
    /// Where the server said the prediction wasm lives (the seat reservation's `predictWasm`).
    pub predict_wasm: Option<String>,
    pub target_ws_url: String,
    pub core: ClientState,
    pub ws: Option<Link>,
    /// WebRTC settings; `None` for a WebSocket-only room.
    pub rtc: Option<RtcSetup>,
    /// Bumped whenever the link is replaced or dropped, so a late async open is ignored.
    pub conn_gen: u32,
    /// Connections opened so far: a reconnect always uses the WebSocket.
    pub opened: u32,
    pub left: bool,
    pub msg_handlers: FxHashMap<String, js_sys::Function>,
    pub enum_listeners: Rc<Vec<js_sys::Function>>,
    pub msg_schema: Rc<Vec<EnumVariant>>,
    /// The server→client enum (`__server_schema`); `onEnum` decodes with it when present.
    pub server_schema: Rc<Vec<EnumVariant>>,
    /// The same enum as the generated client knows it (`setEventSchema`): types the JSON events when the
    /// room does not announce `__server_schema`.
    pub event_schema: Rc<Vec<EnumVariant>>,
    pub input_schema: Vec<EnumVariant>,
    /// FNV-1a hashes (hex) of the schema texts the server sent: `msg`, `server`, `input` (see `schemaHashes`).
    pub schema_hashes: Vec<(&'static str, String)>,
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

/// An entity id given as a number or as a view with an `id`.
fn entity_id(entity: &JsValue) -> Option<i32> {
    entity.as_f64().or_else(|| opt(entity, "id").as_f64()).map(|v| v as i32)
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

thread_local! {
    /// Compiled game modules by content digest.
    static MODULE_CACHE: RefCell<std::collections::HashMap<String, js_sys::WebAssembly::Module>> =
        RefCell::new(std::collections::HashMap::new());
}

/// A no-op stub for every function import of `module`, so the authoritative
/// `game.wasm` instantiates in the browser without host imports.
fn stub_imports(module: &js_sys::WebAssembly::Module) -> js_sys::Object {
    let imports = js_sys::Object::new();
    for d in js_sys::WebAssembly::Module::imports(module).iter() {
        let get = |k: &str| js_sys::Reflect::get(&d, &k.into()).unwrap_or(JsValue::UNDEFINED);
        let (m, n, kind) = (get("module"), get("name"), get("kind"));
        let ns = match js_sys::Reflect::get(&imports, &m) {
            Ok(v) if v.is_object() => v,
            _ => {
                let o: JsValue = js_sys::Object::new().into();
                let _ = js_sys::Reflect::set(&imports, &m, &o);
                o
            }
        };
        let val: JsValue = match kind.as_string().as_deref() {
            Some("function") => js_sys::Function::new_no_args("return 0").into(),
            _ => continue,
        };
        let _ = js_sys::Reflect::set(&ns, &n, &val);
    }
    imports
}

#[wasm_bindgen]
pub struct Room {
    pub(crate) inner: Rc<RefCell<RoomInner>>,
}

/// FNV-1a 64 of `bytes` as 16 lowercase hex digits (the `cyg` CLI hashes the same schema texts).
pub(crate) fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn record_schema_hash(hashes: &mut Vec<(&'static str, String)>, part: &'static str, payload: &[u8]) {
    hashes.retain(|(p, _)| *p != part);
    hashes.push((part, fnv1a_hex(payload)));
}

#[wasm_bindgen]
impl Room {
    #[wasm_bindgen(getter, js_name = roomId)]
    pub fn room_id(&self) -> String {
        self.inner.borrow().room_id.clone()
    }

    /// URL of the prediction wasm the server announced when it seated us, if it announced one.
    #[wasm_bindgen(getter, js_name = predictWasmUrl)]
    pub fn predict_wasm_url(&self) -> Option<String> {
        self.inner.borrow().predict_wasm.clone()
    }

    #[wasm_bindgen(getter, js_name = sessionId)]
    pub fn session_id(&self) -> String {
        self.inner.borrow().session_id.clone()
    }

    #[wasm_bindgen(getter, js_name = reconnectionToken)]
    pub fn reconnection_token(&self) -> String {
        self.inner.borrow().target_ws_url.clone()
    }

    /// What carries this room right now: `"webrtc"`, `"ws"`, or `"none"` while connecting.
    #[wasm_bindgen(getter)]
    pub fn transport(&self) -> String {
        match &self.inner.borrow().ws {
            Some(link) if link.is_rtc() => "webrtc",
            Some(_) => "ws",
            None => "none",
        }
        .to_owned()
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
        let _ = crate::js::set(&obj, "tick", &JsValue::from(tick));
        let _ = crate::js::set(&obj, "serverTime", &JsValue::from_f64(server_time));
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

    /// `fields`: a name, a list, or `{ name: true | { angle: "degrees" | "radians" | turn, snap } }`.
    /// `options`: `{ delay = 100, extrapolate = 100, curved = false }`, or (legacy)
    /// a delay in milliseconds with `curved` as the third argument.
    pub fn interpolate(
        &self,
        fields: JsValue,
        options: JsValue,
        curved: Option<bool>,
    ) -> Result<(), JsValue> {
        let rules = parse_rules(&fields)?;
        let mut b = self.inner.borrow_mut();
        if options.is_object() {
            let num = |key, default| opt(&options, key).as_f64().unwrap_or(default);
            b.core.set_interpolation(num("delay", 100.0), num("extrapolate", 100.0));
            b.core
                .set_curved_interpolation(opt(&options, "curved").as_bool().unwrap_or(false));
        } else {
            if let Some(delay) = options.as_f64() {
                b.core.set_interpolation(delay, delay);
            }
            if let Some(c) = curved {
                b.core.set_curved_interpolation(c);
            }
        }
        for (name, rule) in rules {
            b.core.interpolate(&name, rule);
        }
        Ok(())
    }

    /// Dead-reckon `field` of `entity` (id or view) to `time` (default `renderTime`),
    /// extrapolating at most `maxExtrapMs` (100) past the newest sample.
    pub fn reckon(
        &self,
        entity: JsValue,
        field: &str,
        time: Option<f64>,
        max_extrap_ms: Option<f64>,
    ) -> Option<f32> {
        let id = entity
            .as_f64()
            .or_else(|| opt(&entity, "id").as_f64())? as i32;
        let mut b = self.inner.borrow_mut();
        let t = time.or_else(|| b.core.render_time(now_ms()))?;
        b.core.reckon_f32(id, field, t, max_extrap_ms.unwrap_or(100.0))
    }

    pub fn sample(&self, entity_id: i32, field: &str, time: Option<f64>) -> Option<f32> {
        let mut b = self.inner.borrow_mut();
        let t = time.or_else(|| b.core.render_time(now_ms()))?;
        b.core.sample_f32(entity_id, field, t)
    }

    pub fn predict(
        &self,
        entity_id: i32,
        fields: JsValue,
        step_fn: js_sys::Function,
    ) -> Result<Prediction, JsValue> {
        let parsed = parse_rules(&fields)?;
        let names: Vec<String> = parsed.iter().map(|(n, _)| n.clone()).collect();
        let rules = parsed.into_iter().map(|(name, rule)| (name.into(), rule)).collect();
        self.inner.borrow_mut().core.predict(entity_id, rules);
        Ok(Prediction {
            entity_id,
            target: StepTarget::Js(step_fn),
            inner: Rc::clone(&self.inner),
            world_fn: None,
            fields: names,
        })
    }

    #[wasm_bindgen(js_name = predictWasm)]
    pub async fn predict_wasm(
        &self,
        entity_id: i32,
        arg2: JsValue,
        arg3: Option<JsValue>,
    ) -> Result<Prediction, JsValue> {
        let (explicit_fields, wasm_source) = if js_sys::Array::is_array(&arg2) {
            let src = arg3.clone().ok_or_else(|| JsValue::from_str("predictWasm: missing wasm source"))?;
            (Some(parse_rules(&arg2)?), src)
        } else {
            let opts_fields = match &arg3 {
                Some(opts) if opts.is_object() => {
                    let fval = opt(opts, "fields");
                    if fval.is_undefined() || fval.is_null() {
                        None
                    } else {
                        Some(parse_rules(&fval)?)
                    }
                }
                _ => None,
            };
            (opts_fields, arg2)
        };

        let instance = if wasm_source.is_instance_of::<js_sys::WebAssembly::Instance>() {
            wasm_source
        } else if wasm_source.is_instance_of::<js_sys::WebAssembly::Module>() {
            let module: js_sys::WebAssembly::Module = wasm_source.unchecked_into();
            let imports = stub_imports(&module);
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
            let digest = arg3
                .as_ref()
                .filter(|o| o.is_object())
                .and_then(|o| opt(o, "digest").as_string());
            let cached = digest
                .as_ref()
                .and_then(|d| MODULE_CACHE.with(|c| c.borrow().get(d).cloned()));
            let module = match cached {
                Some(m) => m,
                None => {
                    let m: js_sys::WebAssembly::Module = JsFuture::from(
                        js_sys::WebAssembly::compile(&js_sys::Uint8Array::new(&bytes)),
                    )
                    .await?
                    .unchecked_into();
                    if let Some(d) = digest {
                        MODULE_CACHE.with(|c| c.borrow_mut().insert(d, m.clone()));
                    }
                    m
                }
            };
            let imports = stub_imports(&module);
            JsFuture::from(js_sys::WebAssembly::instantiate_module(&module, &imports)).await?
        };

        let wasm = WasmStep::from_instance(&instance)?;
        let options = arg3.as_ref().filter(|o| o.is_object() && !js_sys::Array::is_array(o));
        let world_fn = options
            .and_then(|o| opt(o, "world").dyn_into::<js_sys::Function>().ok());
        match &wasm.world {
            Some(w) => {
                if world_fn.is_none() {
                    return Err(JsValue::from_str(
                        "this predict module takes a world: pass options.world = (ctx) => snapshot",
                    ));
                }
                if let Some(want) = options.and_then(|o| opt(o, "worldVersion").as_f64())
                    && want as i64 as u32 != w.version
                {
                    return Err(JsValue::from_str(&format!(
                        "world schema version {} does not match options.worldVersion {}",
                        w.version, want as i64 as u32
                    )));
                }
            }
            None if world_fn.is_some() => {
                web_sys::console::warn_1(&JsValue::from_str(
                    "predictWasm: this module has no cyg_world_buf; options.world is ignored",
                ));
            }
            None => {}
        }
        let angles = WasmStep::read_angles(&instance)?;
        let fields = match explicit_fields {
            Some(f) if !f.is_empty() => f,
            _ => WasmStep::read_fields(&instance)?
                .ok_or_else(|| {
                    JsValue::from_str("predictWasm requires cyg_fields() export or options.fields")
                })?
                .into_iter()
                .map(|f| {
                    // facings the module marked `#[predict(angle)]` take the short way round
                    let rule = if angles.contains(&f) {
                        rule_for(Some("radians"), None, 0.0)
                    } else {
                        FieldRule::default()
                    };
                    (f, rule)
                })
                .collect(),
        };
        let names: Vec<String> = fields.iter().map(|(n, _)| n.clone()).collect();
        let rules = fields
            .into_iter()
            .map(|(name, rule)| (name.into(), rule))
            .collect();
        self.inner.borrow_mut().core.predict(entity_id, rules);
        Ok(Prediction {
            entity_id,
            target: StepTarget::Wasm(wasm),
            inner: Rc::clone(&self.inner),
            world_fn,
            fields: names,
        })
    }

    /// `{ kind = 0, token = 0, pos = [0,0,0], vel = [0,0,0] }` -> local id.
    #[wasm_bindgen(js_name = spawnPredict)]
    pub fn spawn_predict(&self, options: JsValue) -> u32 {
        let kind = opt(&options, "kind").as_f64().unwrap_or(0.0) as u16;
        let token = to_u64(&opt(&options, "token"));
        let pos = vec3(&opt(&options, "pos"));
        let vel = vec3(&opt(&options, "vel"));
        self.inner.borrow_mut().core.spawn_predict(kind, token, pos, vel)
    }

    /// Link a predicted spawn to the server's entity: by `token` when given, else
    /// the oldest of `kind`. Returns the local id, or `undefined` if none matched.
    #[wasm_bindgen(js_name = confirmSpawn)]
    pub fn confirm_spawn(&self, server_entity_id: i32, options: JsValue) -> Option<u32> {
        let born = opt(&options, "serverBornMs").as_f64().filter(|b| *b >= 0.0);
        let token = opt(&options, "token");
        let mut b = self.inner.borrow_mut();
        if token.is_undefined() || token.is_null() {
            let kind = opt(&options, "kind")
                .as_f64()
                .filter(|k| *k >= 0.0)
                .map(|k| k as u16);
            b.core.confirm_spawn_fifo(kind, server_entity_id, born)
        } else {
            b.core.confirm_spawn_token(to_u64(&token), server_entity_id, born)
        }
    }

    /// `[x, y, z]` of a predicted spawn, or `null`.
    #[wasm_bindgen(js_name = spawnPos)]
    pub fn spawn_pos(&self, local_id: u32) -> JsValue {
        match self.inner.borrow().core.spawn_entry(local_id) {
            Some(e) => {
                let out = js_sys::Array::new();
                for v in e.pos.to_array() {
                    out.push(&JsValue::from_f64(f64::from(v)));
                }
                out.into()
            }
            None => JsValue::NULL,
        }
    }

    /// The server entity a predicted spawn was confirmed as, or `null`.
    #[wasm_bindgen(js_name = spawnServerId)]
    pub fn spawn_server_id(&self, local_id: u32) -> Option<i32> {
        self.inner
            .borrow()
            .core
            .spawn_entry(local_id)
            .and_then(|e| e.server_entity_id)
    }

    #[wasm_bindgen(js_name = spawnCount)]
    pub fn spawn_count(&self) -> u32 {
        self.inner.borrow().core.spawn_count() as u32
    }

    /// `{ key = 0, simBorn = true, graceTicks = 0 }`; `false` if already pending.
    #[wasm_bindgen(js_name = predictEvent)]
    pub fn predict_event(&self, channel_id: u32, options: JsValue) -> bool {
        let key = to_u64(&opt(&options, "key"));
        let sim_born = opt(&options, "simBorn").as_bool().unwrap_or(true);
        let grace = opt(&options, "graceTicks").as_f64().unwrap_or(0.0) as u32;
        self.inner
            .borrow_mut()
            .core
            .predict_event(channel_id, key, sim_born, grace)
    }

    /// Confirm `(channel, key)`, or the oldest of the channel when `key` is omitted.
    #[wasm_bindgen(js_name = confirmEvent)]
    pub fn confirm_event(&self, channel_id: u32, key: JsValue) -> bool {
        let mut b = self.inner.borrow_mut();
        if key.is_undefined() || key.is_null() {
            b.core.confirm_predicted_channel(channel_id).is_some()
        } else {
            b.core.confirm_predicted_event(channel_id, to_u64(&key))
        }
    }

    #[wasm_bindgen(js_name = rejectEvent)]
    pub fn reject_event(&self, channel_id: u32, key: JsValue) -> bool {
        self.inner
            .borrow_mut()
            .core
            .reject_predicted_event(channel_id, to_u64(&key))
    }

    #[wasm_bindgen(js_name = hasPredictedEvent)]
    pub fn has_predicted_event(&self, channel_id: u32, key: JsValue) -> bool {
        self.inner
            .borrow()
            .core
            .has_predicted_event(channel_id, to_u64(&key))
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

    /// Rolling prediction drift `{ ema, peak }`.
    #[wasm_bindgen(js_name = driftMetrics)]
    pub fn drift_metrics(&self) -> JsValue {
        let d = self.inner.borrow().core.drift();
        let obj = js_sys::Object::new();
        let _ = crate::js::set(&obj, "ema", &JsValue::from_f64(f64::from(d.ema)));
        let _ = crate::js::set(&obj, "peak", &JsValue::from_f64(f64::from(d.peak)));
        obj.into()
    }

    /// Bind `(entity, field)` to the composite sim reconciler. `options`: `{ angle, snap }`
    /// (`angle`: `"degrees" | "radians" | <full turn>`).
    #[wasm_bindgen(js_name = simBind)]
    pub fn sim_bind(&self, entity: JsValue, field: &str, options: JsValue) -> bool {
        let Some(id) = entity_id(&entity) else {
            return false;
        };
        let angle = opt(&options, "angle");
        let rule = rule_for(angle.as_string().as_deref(), angle.as_f64(), opt(&options, "snap").as_f64().unwrap_or(0.0));
        self.inner.borrow_mut().core.sim_bind(id, field, rule)
    }

    #[wasm_bindgen(js_name = simClear)]
    pub fn sim_clear(&self) {
        self.inner.borrow_mut().core.sim_clear();
    }

    /// Authoritative composite pose `{ values, revision }`, or `null` until known.
    #[wasm_bindgen(js_name = simServer)]
    pub fn sim_server(&self) -> JsValue {
        let b = self.inner.borrow();
        let Some((values, revision)) = b.core.sim_server() else {
            return JsValue::NULL;
        };
        let obj = js_sys::Object::new();
        let _ = crate::js::set(&obj, "values", &js_sys::Float32Array::from(values));
        let _ = crate::js::set(&obj, "revision", &JsValue::from_f64(f64::from(revision)));
        obj.into()
    }

    #[wasm_bindgen(js_name = simCorrect)]
    pub fn sim_correct(&self, values: &[f32]) {
        self.inner.borrow_mut().core.sim_correct(values);
    }

    #[wasm_bindgen(js_name = simAdvance)]
    pub fn sim_advance(&self, values: &[f32]) {
        self.inner.borrow_mut().core.sim_advance(values);
    }

    /// Render pose of the composite reconciler after `dt` seconds (default 0.016),
    /// decaying offsets at `rate` per second (default 12); `null` if nothing is bound.
    #[wasm_bindgen(js_name = simView)]
    pub fn sim_view(&self, dt: Option<f32>, rate: Option<f32>) -> JsValue {
        let mut out = Vec::new();
        let bound = self
            .inner
            .borrow_mut()
            .core
            .sim_view(dt.unwrap_or(0.016), rate.unwrap_or(12.0), &mut out);
        if bound {
            js_sys::Float32Array::from(&out[..]).into()
        } else {
            JsValue::NULL
        }
    }

    /// The server's ticks a second, once seated.
    #[wasm_bindgen(getter, js_name = tickRate)]
    pub fn tick_rate(&self) -> Option<u16> {
        self.inner.borrow().core.tick_rate()
    }

    /// Commands the server has not acknowledged, oldest first: `[{ number, data }]`.
    /// FNV-1a 64 hashes (16 hex digits) of the schema texts the server announced so far, by part:
    /// `{ msg?, server?, input? }`. The generated client compares them with its own `SCHEMA_HASHES`.
    #[wasm_bindgen(getter, js_name = schemaHashes)]
    pub fn schema_hashes(&self) -> JsValue {
        let obj = js_sys::Object::new();
        for (part, hash) in &self.inner.borrow().schema_hashes {
            let _ = crate::js::set(&obj, part, &JsValue::from_str(hash));
        }
        obj.into()
    }

    /// The server-message schema JSON the client was generated from (`SERVER_SCHEMA` in `cyg.gen.ts`): names
    /// the `i64` / `u64` fields of the JSON events, which are delivered as exact `bigint`s.
    #[wasm_bindgen(js_name = setEventSchema)]
    pub fn set_event_schema(&self, schema_json: &str) {
        if let Some(variants) = parse_schema(schema_json) {
            self.inner.borrow_mut().event_schema = Rc::new(variants);
        }
    }

    #[wasm_bindgen(getter, js_name = pendingCommands)]
    pub fn pending_commands(&self) -> js_sys::Array {
        let b = self.inner.borrow();
        let out = js_sys::Array::new();
        for (number, data) in b.core.pending_commands() {
            let obj = js_sys::Object::new();
            let _ = crate::js::set(&obj, "number", &JsValue::from_f64(f64::from(number)));
            let _ = crate::js::set(&obj, "data", &js_sys::Uint8Array::from(data));
            out.push(&obj);
        }
        out
    }

    /// `{ number, tick }` of the latest acknowledged command, or `undefined`.
    #[wasm_bindgen(getter, js_name = lastCommandAck)]
    pub fn last_command_ack(&self) -> JsValue {
        let Some((number, tick)) = self.inner.borrow().core.command_ack() else {
            return JsValue::UNDEFINED;
        };
        let obj = js_sys::Object::new();
        let _ = crate::js::set(&obj, "number", &JsValue::from_f64(f64::from(number)));
        let _ = crate::js::set(&obj, "tick", &JsValue::from_f64(f64::from(tick)));
        obj.into()
    }

    /// Send raw input bytes (`reliable` defaults to false, `tick` to 0).
    #[wasm_bindgen(js_name = sendInput)]
    pub fn send_input(&self, bytes: &[u8], reliable: Option<bool>, tick: Option<u32>) {
        let mut inner = self.inner.borrow_mut();
        let frame = inner.core.encode_input(reliable.unwrap_or(false), tick.unwrap_or(0), bytes);
        if !inner.core.session.hold(&frame)
            && let Some(ws) = &inner.ws
        {
            ws.send(&frame);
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
        let mut scratch = std::mem::take(&mut self.inner.borrow_mut().send_scratch);
        scratch.clear();
        if let Some(s) = data.as_string() {
            scratch.extend_from_slice(s.as_bytes());
        } else if data.is_instance_of::<js_sys::Uint8Array>() {
            let arr = js_sys::Uint8Array::from(data);
            scratch.resize(arr.length() as usize, 0);
            arr.copy_to(&mut scratch);
        } else if let Ok(json) = js_sys::JSON::stringify(&data) {
            scratch.extend_from_slice(json.as_string().unwrap_or_default().as_bytes());
        }
        let mut inner = self.inner.borrow_mut();
        let frame = inner.core.encode_message(kind, &scratch);
        if !inner.core.session.hold(&frame)
            && let Some(ws) = &inner.ws
        {
            ws.send(&frame);
        }
        // Keep the allocation for the next send.
        inner.send_scratch = scratch;
    }

    #[wasm_bindgen(js_name = sendEnum)]
    pub fn send_enum(&self, data: &[u8]) {
        let mut inner = self.inner.borrow_mut();
        let frame = inner.core.encode_message("__bin", data);
        if !inner.core.session.hold(&frame)
            && let Some(ws) = &inner.ws
        {
            ws.send(&frame);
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
        if !ws.is_open() {
            return None;
        }
        ws.send(&frame);
        Some(inner.core.last_command())
    }

    pub fn ping(&self, cb: js_sys::Function) {
        let mut inner = self.inner.borrow_mut();
        inner.next_nonce = inner.next_nonce.wrapping_add(1);
        let nonce = inner.next_nonce;
        inner.pings.insert(nonce, (now_ms(), cb));
        let frame = inner.core.encode_ping(nonce);
        if let Some(ws) = &inner.ws {
            ws.send(&frame);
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
                    ws.send(&frame);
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
    pub(crate) async fn connect(
        room_id: String,
        ws_url: String,
        rtc: Option<RtcSetup>,
    ) -> Result<Self, JsValue> {
        Self::connect_with(room_id, ws_url, rtc, |_| {}).await
    }

    pub(crate) async fn connect_with(
        room_id: String,
        ws_url: String,
        rtc: Option<RtcSetup>,
        setup: impl FnOnce(&Self),
    ) -> Result<Self, JsValue> {
        let mut core = ClientState::default();
        core.track_changes();
        core.session.start(ReconnectPolicy::default(), true, now_u64());

        let inner = Rc::new(RefCell::new(RoomInner {
            send_scratch: Vec::new(),
            room_id,
            session_id: String::new(),
            predict_wasm: None,
            target_ws_url: ws_url,
            core,
            ws: None,
            rtc,
            conn_gen: 0,
            opened: 0,
            left: false,
            msg_handlers: FxHashMap::default(),
            enum_listeners: Rc::new(Vec::new()),
            msg_schema: Rc::new(Vec::new()),
            server_schema: Rc::new(Vec::new()),
            event_schema: Rc::new(Vec::new()),
            input_schema: Vec::new(),
            schema_hashes: Vec::new(),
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
        Self::start_clock_timer(&inner);
        Self::leave_on_pagehide(&inner);
        Ok(room)
    }

    /// Open the connection: WebRTC data channels first when asked for (first attempt only),
    /// otherwise, or if they cannot be set up in `auto` mode, the game WebSocket.
    fn open_socket(inner: &Rc<RefCell<RoomInner>>) {
        let rtc = {
            let mut b = inner.borrow_mut();
            b.conn_gen = b.conn_gen.wrapping_add(1);
            b.opened += 1;
            let first = b.opened == 1;
            b.rtc
                .clone()
                .filter(|r| first && r.mode != TransportMode::Ws && !r.seat_token.is_empty())
                // No RTCPeerConnection (Node): straight to the WebSocket, no async detour.
                .filter(|r| RtcLink::supported() || r.mode == TransportMode::WebRtc)
        };
        match rtc {
            Some(setup) => Self::open_rtc(inner, setup),
            None => Self::open_ws(inner),
        }
    }

    fn open_rtc(inner: &Rc<RefCell<RoomInner>>, setup: RtcSetup) {
        let (generation, room_id) = {
            let b = inner.borrow();
            (b.conn_gen, b.room_id.clone())
        };
        let weak = Rc::downgrade(inner);
        wasm_bindgen_futures::spawn_local(async move {
            let on_packet: Rc<dyn Fn(Vec<u8>, bool)> = {
                let weak = weak.clone();
                Rc::new(move |bytes, reliable| {
                    if let Some(cell) = weak.upgrade()
                        && cell.borrow().conn_gen == generation
                    {
                        Self::handle_datagram(&cell, &bytes, reliable);
                    }
                })
            };
            let on_close: Rc<dyn Fn()> = {
                let weak = weak.clone();
                Rc::new(move || {
                    let Some(cell) = weak.upgrade() else { return };
                    if cell.borrow().conn_gen != generation {
                        return;
                    }
                    cell.borrow_mut().core.session.closed(1006, now_u64());
                    Self::run_session(&cell);
                })
            };
            let result = RtcLink::open(&setup, &room_id, RTC_SETUP_MS, on_packet, on_close).await;
            let Some(cell) = weak.upgrade() else { return };
            if cell.borrow().conn_gen != generation {
                return; // abandoned or replaced meanwhile; dropping the link closes it
            }
            match result {
                Ok(link) => {
                    let mut b = cell.borrow_mut();
                    let join = b.core.encode_join(&setup.seat_token);
                    link.send(&join);
                    b.ws = Some(Link::Rtc(link));
                }
                Err(err) if setup.mode == TransportMode::Auto => {
                    web_sys::console::warn_1(&JsValue::from_str(&format!(
                        "cyg-web: WebRTC unavailable ({}); using WebSocket",
                        err.as_string().unwrap_or_else(|| format!("{err:?}"))
                    )));
                    Self::open_ws(&cell);
                }
                Err(err) => {
                    web_sys::console::error_1(&JsValue::from_str(&format!(
                        "cyg-web: WebRTC connect failed: {}",
                        err.as_string().unwrap_or_else(|| format!("{err:?}"))
                    )));
                    cell.borrow_mut().core.session.closed(1006, now_u64());
                    Self::run_session(&cell);
                }
            }
        });
    }

    fn open_ws(inner: &Rc<RefCell<RoomInner>>) {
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
        // One scratch buffer for every inbound packet instead of a fresh `Vec` each.
        let mut packet_buf: Vec<u8> = Vec::new();
        let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let Some(cell) = weak_msg.upgrade() else {
                return;
            };
            let data = ev.data();
            let view = if let Some(ab) = data.dyn_ref::<js_sys::ArrayBuffer>() {
                js_sys::Uint8Array::new(ab)
            } else if let Some(u8arr) = data.dyn_ref::<js_sys::Uint8Array>() {
                u8arr.clone()
            } else {
                return;
            };
            packet_buf.resize(view.length() as usize, 0);
            view.copy_to(&mut packet_buf);
            Self::handle_packet(&cell, &packet_buf);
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
        borrow.ws = Some(Link::Ws(ws));
    }

    fn handle_packet(inner: &Rc<RefCell<RoomInner>>, bytes: &[u8]) {
        {
            let mut b = inner.borrow_mut();
            b.core.set_time(now_ms());
            b.core.feed_packet(bytes);
        }
        Self::drain_events(inner);
    }

    /// A framed datagram off a WebRTC data channel (fragments reassembled by the core).
    fn handle_datagram(inner: &Rc<RefCell<RoomInner>>, bytes: &[u8], reliable: bool) {
        {
            let mut b = inner.borrow_mut();
            b.core.set_time(now_ms());
            b.core.feed_datagram_on(bytes, now_u64(), reliable);
        }
        Self::drain_events(inner);
    }

    fn drain_events(inner: &Rc<RefCell<RoomInner>>) {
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
                ClientEvent::EntityRemoved(_) => {
                    // `dispatch_changes` already fires `remove_listeners` via `CHANGE_GONE`.
                }
                ClientEvent::Pong { nonce } => {
                    let hit = inner.borrow_mut().pings.remove(&nonce);
                    if let Some((sent, cb)) = hit {
                        let _ = cb.call1(&JsValue::NULL, &JsValue::from_f64(now_ms() - sent));
                    }
                }
                ClientEvent::CommandAck { number, tick } => {
                    let cbs = Rc::clone(&inner.borrow().ack_listeners);
                    for cb in cbs.iter() {
                        let _ = cb.call2(&JsValue::NULL, &JsValue::from(number), &JsValue::from(tick));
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
                            // `(serverMs, inputSeq, payload)`, as `cyg.js`.
                            let _ = cb.call3(
                                &JsValue::NULL,
                                &JsValue::from(server_ms),
                                &JsValue::from(input_seq),
                                &arr,
                            );
                        }
                    }
                }
                ClientEvent::Message { kind, payload } => {
                    if kind == "__bin_schema" {
                        let text = String::from_utf8_lossy(&payload);
                        record_schema_hash(&mut inner.borrow_mut().schema_hashes, "msg", &payload);
                        if let Some(variants) = parse_schema(&text) {
                            inner.borrow_mut().msg_schema = Rc::new(variants);
                        }
                        continue;
                    }
                    if kind == "__server_schema" {
                        let text = String::from_utf8_lossy(&payload);
                        record_schema_hash(&mut inner.borrow_mut().schema_hashes, "server", &payload);
                        if let Some(variants) = parse_schema(&text) {
                            inner.borrow_mut().server_schema = Rc::new(variants);
                        }
                        continue;
                    }
                    if kind == "__input_schema" {
                        let text = String::from_utf8_lossy(&payload);
                        record_schema_hash(&mut inner.borrow_mut().schema_hashes, "input", &payload);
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
                                if b.server_schema.is_empty() {
                                    Rc::clone(&b.msg_schema)
                                } else {
                                    Rc::clone(&b.server_schema)
                                },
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
                    let schema = {
                        let b = inner.borrow();
                        if b.server_schema.is_empty() { Rc::clone(&b.event_schema) } else { Rc::clone(&b.server_schema) }
                    };
                    let decoded = parse_event_json(&text, &schema, &kind)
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
                        let _ = crate::js::set(&obj, "type", &kind.into());
                        if let Some(src) = decoded.dyn_ref::<js_sys::Object>()
                            && !decoded.is_null()
                        {
                            let _ = js_sys::Object::assign(&obj, src);
                        } else {
                            let _ = crate::js::set(&obj, "value", &decoded);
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
        Self::pump_clock(inner);
        Self::run_session(inner);
    }

    /// Closing the tab must free the seat at once, and a page that may come back must not keep it for the
    /// server's idle timeout (about 30 s) on a connection nobody is using.
    ///
    /// * `pagehide` (not persisted): the page is gone, send the consented leave.
    /// * `pagehide` with `persisted` (the back/forward cache) over the WebSocket: the page may be restored, but
    ///   a cached page may also be evicted without any further event. So the link is closed now, as a drop,
    ///   and the server applies the room's own policy at once: the seat is held for as long as the room's `allow_reconnection` says, or
    ///   freed. The session schedules a reconnect, which only runs if the page runs again.
    /// * `pagehide` over WebRTC, persisted or not: the page cannot be restored (Chrome reports `persisted` for
    ///   it anyway, then drops it), so it is the consented leave.
    /// * `pageshow` with `persisted`: the page was restored, so reconnect without waiting for the retry timer.
    ///   Within the room's window the seat resumes; after it, the attempt fails and the room reports the leave.
    ///
    /// A no-op outside a browser window (Node, workers have no `pagehide`).
    fn leave_on_pagehide(inner: &Rc<RefCell<RoomInner>>) {
        let global = js_sys::global();
        let Ok(add) = js_sys::Reflect::get(&global, &"addEventListener".into()) else { return };
        let Ok(add) = add.dyn_into::<js_sys::Function>() else { return };
        if js_sys::Reflect::get(&global, &"document".into()).is_ok_and(|d| d.is_undefined()) {
            return;
        }
        let persisted = |ev: &JsValue| js_sys::Reflect::get(ev, &"persisted".into()).is_ok_and(|p| p.is_truthy());
        let weak = Rc::downgrade(inner);
        let on_hide = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
            let Some(inner) = weak.upgrade() else { return };
            // A WebRTC page is never restored (browsers keep a page with a live peer connection out of the
            // cache), and closing the peer connection tells the server nothing: leave for good.
            let rtc = inner.borrow().ws.as_ref().is_some_and(Link::is_rtc);
            if persisted(&ev) && !rtc {
                Self::suspend(&inner);
            } else {
                Room { inner }.leave(Some(true));
            }
        });
        let _ = add.call2(&global, &"pagehide".into(), on_hide.as_ref().unchecked_ref());
        on_hide.forget();
        let weak = Rc::downgrade(inner);
        let on_show = Closure::<dyn FnMut(JsValue)>::new(move |ev: JsValue| {
            let Some(inner) = weak.upgrade() else { return };
            if persisted(&ev) {
                Self::resume(&inner);
            }
        });
        let _ = add.call2(&global, &"pageshow".into(), on_show.as_ref().unchecked_ref());
        on_show.forget();
    }

    /// The page enters the back/forward cache: close the link as a drop (see `leave_on_pagehide`).
    fn suspend(inner: &Rc<RefCell<RoomInner>>) {
        {
            let mut b = inner.borrow_mut();
            if b.left || !b.core.session.is_seated() {
                return;
            }
            b.conn_gen = b.conn_gen.wrapping_add(1); // the close of this link is ours: ignore its events
            if let Some(ws) = b.ws.take() {
                ws.close_silently();
            }
            b.core.session.closed(1006, now_u64());
        }
        Self::run_session(inner);
    }

    /// The page left the back/forward cache: resume the seat now if the link is down.
    fn resume(inner: &Rc<RefCell<RoomInner>>) {
        {
            let mut b = inner.borrow_mut();
            if b.left || b.ws.as_ref().is_some_and(Link::is_open) {
                return;
            }
            if !b.core.session_reconnect(now_u64()) {
                return;
            }
        }
        Self::run_session(inner);
    }

    /// Send a clock ping when one is due, so `serverTime` / `renderTime` work with no setup.
    fn pump_clock(inner: &Rc<RefCell<RoomInner>>) {
        let mut b = inner.borrow_mut();
        if b.left || b.session_id.is_empty() {
            return;
        }
        if let Some(frame) = b.core.clock_ping(now_ms())
            && let Some(ws) = &b.ws
            && ws.is_open()
        {
            ws.send(&frame);
        }
    }

    /// Keep the clock pinging while the room is open, even when no packet arrives to drive it
    /// (the timer is `unref`ed under Node, so it never keeps a process alive).
    fn start_clock_timer(inner: &Rc<RefCell<RoomInner>>) {
        let weak = Rc::downgrade(inner);
        let handle = Rc::new(RefCell::new(JsValue::UNDEFINED));
        let handle2 = Rc::clone(&handle);
        let global = js_sys::global();
        let cb = Closure::<dyn FnMut()>::new(move || {
            let alive = weak.upgrade().filter(|c| !c.borrow().left);
            let Some(cell) = alive else {
                let g = js_sys::global();
                if let Ok(f) = js_sys::Reflect::get(&g, &"clearInterval".into())
                    && let Ok(f) = f.dyn_into::<js_sys::Function>()
                {
                    let _ = f.call1(&g, &handle2.borrow());
                }
                return;
            };
            Self::pump_clock(&cell);
        });
        if let Ok(f) = js_sys::Reflect::get(&global, &"setInterval".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
            && let Ok(h) = f.call2(&global, cb.as_ref().unchecked_ref(), &JsValue::from(200))
        {
            if let Ok(unref) = js_sys::Reflect::get(&h, &"unref".into())
                && let Ok(unref) = unref.dyn_into::<js_sys::Function>()
            {
                let _ = unref.call0(&h);
            }
            *handle.borrow_mut() = h;
        }
        cb.forget();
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
            let mut cur = Reader::new(buf.as_slice());
            if let Some(count) = cur.u32() {
                for _ in 0..count {
                    let Some(op) = cur.u8() else { break };
                    match op {
                        CHANGE_GONE => {
                            let Some(id) = cur.i32() else { break };
                            for cb in rm_cbs.iter() {
                                let _ = cb.call2(&JsValue::NULL, &JsValue::NULL, &JsValue::from(id));
                            }
                        }
                        CHANGE_NEW => {
                            let Some(id) = cur.i32() else { break };
                            let Some(kind) = cur.u8() else { break };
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
                            let _ = cur.i32();
                            let _ = cur.u32();
                        }
                        CHANGE_FIELD => {
                            let Some(id) = cur.i32() else { break };
                            let Some(name) = cur.str_u16() else { break };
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
                            let _ = cur.i32();
                            let _ = cur.str_u16();
                            let _ = read_js_value(&mut cur);
                        }
                        CHANGE_ARRAY_ENTRY => {
                            let _ = cur.i32();
                            let _ = cur.u32();
                            let _ = read_js_value(&mut cur);
                        }
                        CHANGE_ROOT => {
                            let _ = cur.i32();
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
                    let mut b = inner.borrow_mut();
                    b.conn_gen = b.conn_gen.wrapping_add(1);
                    if let Some(ws) = b.ws.take() {
                        ws.close(None);
                    }
                }
                Action::Close { consented } => {
                    let mut b = inner.borrow_mut();
                    b.conn_gen = b.conn_gen.wrapping_add(1);
                    if let Some(ws) = b.ws.take() {
                        ws.close(consented.then_some(1000));
                    }
                }
                Action::Ping => {
                    let frame = inner.borrow_mut().core.encode_ping(0);
                    if let Some(ws) = &inner.borrow().ws {
                        ws.send(&frame);
                    }
                }
                Action::Send(frame) => {
                    if let Some(ws) = &inner.borrow().ws {
                        ws.send(&frame);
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
                            let _ = crate::js::set(&err, "code", &JsValue::from(auth_code));
                            let _ = reject.call1(&JsValue::NULL, &err);
                        } else {
                            let err = js_sys::Error::new(&format!("join failed ({code})"));
                            let _ = crate::js::set(&err, "code", &JsValue::from(code));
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
                Self::pump_clock(&cell);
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

fn xy_obj(parts: &[(&str, f32)]) -> JsValue {
    let obj = js_sys::Object::new();
    for (k, v) in parts {
        let _ = crate::js::set(&obj, *k, &JsValue::from_f64(f64::from(*v)));
    }
    obj.into()
}

/// One tagged value of a change batch (`tag` byte, then the payload).
fn read_js_value(r: &mut Reader<'_>) -> Option<JsValue> {
    match r.u8()? {
        0 => Some(JsValue::UNDEFINED),
        1 | 5 => r.i32().map(JsValue::from),
        2 => r.f32().map(|v| JsValue::from_f64(f64::from(v))),
        3 => r.bool().map(JsValue::from),
        4 => r.str_u16().map(JsValue::from_str),
        // 64-bit integers are `bigint`s: a JS number is exact only up to 2^53.
        6 => r.i64().map(JsValue::from),
        7 => r.u64().map(JsValue::from),
        8 => r.f64().map(JsValue::from_f64),
        9 => Some(xy_obj(&[("x", r.f32()?), ("y", r.f32()?)])),
        10 => Some(xy_obj(&[("x", r.f32()?), ("y", r.f32()?), ("z", r.f32()?)])),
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
