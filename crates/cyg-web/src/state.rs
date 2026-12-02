//! Hot-path `RoomState`, `EntityView`, and `Prediction` wrappers for `cyg-web`.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use cyg_client::{Collection, EntityValue};

use crate::now_ms;
use crate::room::RoomInner;

pub(crate) struct WasmStep {
    pub(crate) memory: js_sys::WebAssembly::Memory,
    pub(crate) vals_buf: js_sys::Function,
    pub(crate) cmd_buf: js_sys::Function,
    pub(crate) step_fn: js_sys::Function,
    /// A world-aware module: `cyg_world_buf` and `cyg_predict_step_world`.
    pub(crate) world: Option<WorldStep>,
}

pub(crate) struct WorldStep {
    pub(crate) buf: js_sys::Function,
    pub(crate) step: js_sys::Function,
    /// The parsed `cyg_world_schema`, or `undefined`.
    pub(crate) schema: JsValue,
    pub(crate) version: u32,
}

impl WasmStep {
    pub(crate) fn from_instance(instance: &JsValue) -> Result<Self, JsValue> {
        let exports = js_sys::Reflect::get(instance, &"exports".into())?;
        let memory: js_sys::WebAssembly::Memory =
            js_sys::Reflect::get(&exports, &"memory".into())?.dyn_into()?;
        let vals_buf: js_sys::Function =
            js_sys::Reflect::get(&exports, &"cyg_vals_buf".into())?.dyn_into()?;
        let cmd_buf: js_sys::Function =
            js_sys::Reflect::get(&exports, &"cyg_cmd_buf".into())?.dyn_into()?;
        let step_fn: js_sys::Function =
            js_sys::Reflect::get(&exports, &"cyg_predict_step".into())?.dyn_into()?;
        let func = |name: &str| {
            js_sys::Reflect::get(&exports, &name.into())
                .ok()
                .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
        };
        let world = match (func("cyg_world_buf"), func("cyg_predict_step_world")) {
            (Some(buf), Some(step)) => {
                let schema = match (func("cyg_world_schema_ptr"), func("cyg_world_schema_len")) {
                    (Some(ptr), Some(len)) => {
                        let ptr = ptr.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
                        let len = len.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
                        let bytes = js_sys::Uint8Array::new_with_byte_offset_and_length(
                            &memory.buffer(),
                            ptr,
                            len,
                        )
                        .to_vec();
                        js_sys::JSON::parse(&String::from_utf8_lossy(&bytes))?
                    }
                    _ => JsValue::UNDEFINED,
                };
                let version = match func("cyg_world_schema_version") {
                    // An `i32` result: reinterpret the bits rather than saturate.
                    Some(f) => f.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as i64 as u32,
                    None => 0,
                };
                Some(WorldStep { buf, step, schema, version })
            }
            _ => None,
        };
        Ok(Self {
            memory,
            vals_buf,
            cmd_buf,
            step_fn,
            world,
        })
    }

    pub(crate) fn read_fields(instance: &JsValue) -> Result<Option<Vec<String>>, JsValue> {
        Self::read_names(instance, "cyg_fields")
    }

    /// The facings (radians) the module declares with `#[predict(angle)]` (`cyg_angles`).
    pub(crate) fn read_angles(instance: &JsValue) -> Result<Vec<String>, JsValue> {
        Ok(Self::read_names(instance, "cyg_angles")?.unwrap_or_default())
    }

    /// A name list a module exports as `<export>_ptr` + `<export>_len` (or a packed `<export>()`).
    fn read_names(instance: &JsValue, export: &str) -> Result<Option<Vec<String>>, JsValue> {
        let exports = js_sys::Reflect::get(instance, &"exports".into())?;
        let Ok(mem_val) = js_sys::Reflect::get(&exports, &"memory".into()) else {
            return Ok(None);
        };
        let Ok(memory) = mem_val.dyn_into::<js_sys::WebAssembly::Memory>() else {
            return Ok(None);
        };
        let mut ptr: u32 = 0;
        let mut len: u32 = 0;
        if let (Ok(ptr_fn), Ok(len_fn)) = (
            js_sys::Reflect::get(&exports, &format!("{export}_ptr").into())
                .and_then(|v| v.dyn_into::<js_sys::Function>()),
            js_sys::Reflect::get(&exports, &format!("{export}_len").into())
                .and_then(|v| v.dyn_into::<js_sys::Function>()),
        ) {
            ptr = ptr_fn.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
            len = len_fn.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
        } else if let Ok(fields_fn) = js_sys::Reflect::get(&exports, &export.into())
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let packed = fields_fn.call0(&JsValue::NULL)?;
            if let Ok(bi) = packed.dyn_into::<js_sys::BigInt>() {
                let val = u64::try_from(bi).unwrap_or(0);
                ptr = (val & 0xffff_ffff) as u32;
                len = ((val >> 32) & 0xffff_ffff) as u32;
            }
        }
        if len == 0 {
            return Ok(None);
        }
        let u8arr = js_sys::Uint8Array::new_with_byte_offset_and_length(&memory.buffer(), ptr, len);
        let bytes = u8arr.to_vec();
        let text = String::from_utf8(bytes)
            .map_err(|_| JsValue::from_str("predict module name list is not valid UTF-8"))?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.starts_with('[') {
            let parsed = js_sys::JSON::parse(trimmed)?;
            let arr: js_sys::Array = parsed.dyn_into()?;
            let mut out = Vec::with_capacity(arr.length() as usize);
            for item in arr.iter() {
                if let Some(s) = item.as_string() {
                    out.push(s);
                }
            }
            return Ok(Some(out));
        }
        Ok(Some(
            trimmed
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
        ))
    }

    /// Run the step; `world` is the frozen snapshot of a world-aware module (without
    /// one, such a module runs its 2-argument entry, which skips the step).
    fn call(&self, vals: &mut [f32], cmd: &[u8], world: Option<&[u8]>, entity_id: i32) {
        let vlen = vals.len() as u32;
        let clen = cmd.len() as u32;
        let Ok(vp) = self.vals_buf.call1(&JsValue::NULL, &JsValue::from(vlen)) else {
            return;
        };
        let Ok(cp) = self.cmd_buf.call1(&JsValue::NULL, &JsValue::from(clen)) else {
            return;
        };
        let Some(vptr) = vp.as_f64().map(|n| n as u32) else {
            return;
        };
        let Some(cptr) = cp.as_f64().map(|n| n as u32) else {
            return;
        };

        let world = self.world.as_ref().zip(world);
        let mut wlen = 0u32;
        let mut wptr = 0u32;
        if let Some((w, bytes)) = world {
            wlen = bytes.len() as u32;
            let Ok(wp) = w.buf.call1(&JsValue::NULL, &JsValue::from(wlen)) else {
                return;
            };
            let Some(p) = wp.as_f64().map(|n| n as u32) else {
                return;
            };
            wptr = p;
        }

        let buf = self.memory.buffer();
        let vview = js_sys::Float32Array::new_with_byte_offset_and_length(&buf, vptr, vlen);
        vview.copy_from(vals);
        let cview = js_sys::Uint8Array::new_with_byte_offset_and_length(&buf, cptr, clen);
        cview.copy_from(cmd);
        if let Some((_, bytes)) = world {
            js_sys::Uint8Array::new_with_byte_offset_and_length(&buf, wptr, wlen).copy_from(bytes);
        }

        let ran = match world {
            Some((w, _)) => w.step.call4(
                &JsValue::NULL,
                &JsValue::from(vlen),
                &JsValue::from(clen),
                &JsValue::from(wlen),
                &JsValue::from(entity_id),
            ),
            None => self.step_fn.call3(
                &JsValue::NULL,
                &JsValue::from(vlen),
                &JsValue::from(clen),
                &JsValue::from(entity_id),
            ),
        };
        if ran.is_err() {
            return;
        }
        let buf_after = self.memory.buffer();
        let out_view =
            js_sys::Float32Array::new_with_byte_offset_and_length(&buf_after, vptr, vlen);
        out_view.copy_to(vals);
    }
}

pub(crate) enum StepTarget {
    Js(js_sys::Function),
    Wasm(WasmStep),
}

#[wasm_bindgen]
pub struct RoomState {
    pub(crate) inner: Rc<RefCell<RoomInner>>,
}

#[wasm_bindgen]
pub struct EntityView {
    pub(crate) id: i32,
    pub(crate) inner: Rc<RefCell<RoomInner>>,
}

#[wasm_bindgen]
pub struct Prediction {
    pub(crate) entity_id: i32,
    pub(crate) target: StepTarget,
    pub(crate) inner: Rc<RefCell<RoomInner>>,
    /// `options.world`: called once per input for the snapshot it is predicted in.
    pub(crate) world_fn: Option<js_sys::Function>,
    /// The predicted fields, in slot order (what `view()` lays out).
    pub(crate) fields: Vec<String>,
}

/// A synced `MapSchema` / `ArraySchema` (the nested collections of an entity).
#[wasm_bindgen]
pub struct CollectionView {
    pub(crate) id: i32,
    pub(crate) inner: Rc<RefCell<RoomInner>>,
}

/// A field value as JS: numbers, strings, booleans, `[x, y]`/`[x, y, z]`, and a nested
/// entity or collection as a view.
fn to_js(inner: &Rc<RefCell<RoomInner>>, value: &EntityValue) -> JsValue {
    match value {
        EntityValue::I32(v) => JsValue::from(*v),
        EntityValue::F32(v) => JsValue::from_f64(f64::from(*v)),
        EntityValue::Bool(v) => JsValue::from_bool(*v),
        EntityValue::Str(v) => JsValue::from_str(v),
        // `bigint`: a JS number is exact only up to 2^53.
        EntityValue::I64(v) => JsValue::from(*v),
        EntityValue::U64(v) => JsValue::from(*v),
        EntityValue::F64(v) => JsValue::from_f64(*v),
        EntityValue::Vec2(v) => v.iter().map(|n| JsValue::from_f64(f64::from(*n))).collect::<js_sys::Array>().into(),
        EntityValue::Vec3(v) => v.iter().map(|n| JsValue::from_f64(f64::from(*n))).collect::<js_sys::Array>().into(),
        EntityValue::Ref(id) => resolve_ref(inner, *id),
    }
}

fn resolve_ref(inner: &Rc<RefCell<RoomInner>>, id: i32) -> JsValue {
    let b = inner.borrow();
    if b.core.collection(id).is_some() {
        JsValue::from(CollectionView { id, inner: Rc::clone(inner) })
    } else if b.core.entity_ids().contains(&id) {
        JsValue::from(EntityView { id, inner: Rc::clone(inner) })
    } else {
        JsValue::NULL
    }
}

#[wasm_bindgen]
impl CollectionView {
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> i32 {
        self.id
    }

    /// `"map"` or `"array"`.
    #[wasm_bindgen(getter)]
    pub fn kind(&self) -> String {
        match self.inner.borrow().core.collection(self.id) {
            Some(Collection::Array(_)) => "array",
            _ => "map",
        }
        .to_owned()
    }

    #[wasm_bindgen(getter)]
    pub fn size(&self) -> u32 {
        match self.inner.borrow().core.collection(self.id) {
            Some(Collection::Map(m)) => m.len() as u32,
            Some(Collection::Array(a)) => a.len() as u32,
            None => 0,
        }
    }

    /// Map keys (strings) or array indices (numbers).
    pub fn keys(&self) -> js_sys::Array {
        match self.inner.borrow().core.collection(self.id) {
            Some(Collection::Map(m)) => m.keys().map(|k| JsValue::from_str(k)).collect(),
            Some(Collection::Array(a)) => (0..a.len() as u32).map(JsValue::from).collect(),
            None => js_sys::Array::new(),
        }
    }

    pub fn has(&self, key: JsValue) -> bool {
        match self.inner.borrow().core.collection(self.id) {
            Some(Collection::Map(m)) => key.as_string().is_some_and(|k| m.contains_key(&k)),
            Some(Collection::Array(a)) => key
                .as_f64()
                .is_some_and(|i| i >= 0.0 && a.get(i as usize).is_some_and(Option::is_some)),
            None => false,
        }
    }

    /// The value at a map key or array index; a nested entity or collection is a view.
    pub fn get(&self, key: JsValue) -> JsValue {
        let value = {
            let b = self.inner.borrow();
            match b.core.collection(self.id) {
                Some(Collection::Map(m)) => key.as_string().and_then(|k| m.get(&k).cloned()),
                Some(Collection::Array(a)) => key
                    .as_f64()
                    .filter(|i| *i >= 0.0)
                    .and_then(|i| a.get(i as usize).cloned().flatten()),
                None => None,
            }
        };
        value.map_or(JsValue::UNDEFINED, |v| to_js(&self.inner, &v))
    }

    /// `[[key, value], ...]`.
    pub fn entries(&self) -> js_sys::Array {
        let out = js_sys::Array::new();
        for key in self.keys().iter() {
            let pair = js_sys::Array::of2(&key, &self.get(key.clone()));
            out.push(&pair);
        }
        out
    }

    pub fn values(&self) -> js_sys::Array {
        self.keys().iter().map(|k| self.get(k)).collect()
    }
}

#[wasm_bindgen]
impl EntityView {
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> i32 {
        self.id
    }

    /// Any field as JS (`undefined` if unset); a nested entity or collection is a view.
    pub fn get(&self, field: &str) -> JsValue {
        let value = self.inner.borrow().core.get_field(self.id, field).cloned();
        value.map_or(JsValue::UNDEFINED, |v| to_js(&self.inner, &v))
    }

    /// The nested `MapSchema` / `ArraySchema` in `field`, if it is one.
    pub fn collection(&self, field: &str) -> Option<CollectionView> {
        match self.inner.borrow().core.get_field(self.id, field) {
            Some(EntityValue::Ref(id)) if self.inner.borrow().core.collection(*id).is_some() => {
                Some(CollectionView { id: *id, inner: Rc::clone(&self.inner) })
            }
            _ => None,
        }
    }

    /// The nested entity in `field`, if it is one.
    pub fn entity(&self, field: &str) -> Option<EntityView> {
        match self.inner.borrow().core.get_field(self.id, field) {
            Some(EntityValue::Ref(id)) if self.inner.borrow().core.entity_ids().contains(id) => {
                Some(EntityView { id: *id, inner: Rc::clone(&self.inner) })
            }
            _ => None,
        }
    }

    #[wasm_bindgen(js_name = getI32)]
    pub fn get_i32(&self, field: &str) -> Option<i32> {
        self.inner.borrow().core.get_i32(self.id, field)
    }

    #[wasm_bindgen(js_name = getF32)]
    pub fn get_f32(&self, field: &str) -> Option<f32> {
        self.inner.borrow().core.get_f32(self.id, field)
    }

    #[wasm_bindgen(js_name = getBool)]
    pub fn get_bool(&self, field: &str) -> Option<bool> {
        self.inner.borrow().core.get_bool(self.id, field)
    }

    #[wasm_bindgen(js_name = getStr)]
    pub fn get_str(&self, field: &str) -> Option<String> {
        self.inner
            .borrow()
            .core
            .get_str(self.id, field)
            .map(str::to_owned)
    }

    /// Binary snapshot of this entity for zero-marshaling hot-path reads.
    pub fn dump(&self) -> Option<Vec<u8>> {
        self.inner.borrow().core.dump_entity(self.id)
    }

    pub fn listen(&self, field: String, cb: js_sys::Function) {
        let mut b = self.inner.borrow_mut();
        let entry = b
            .field_listeners
            .entry((self.id, field))
            .or_insert_with(|| std::rc::Rc::new(Vec::new()));
        std::rc::Rc::make_mut(entry).push(cb);
    }
}

#[wasm_bindgen]
impl RoomState {
    #[wasm_bindgen(getter, js_name = entityCount)]
    pub fn entity_count(&self) -> usize {
        self.inner.borrow().core.entity_count()
    }

    #[wasm_bindgen(js_name = entityIds)]
    pub fn entity_ids(&self) -> Vec<i32> {
        self.inner.borrow().core.entity_ids().to_vec()
    }

    /// The synced collection `id` (a `MapSchema` / `ArraySchema`), if there is one.
    pub fn collection(&self, id: i32) -> Option<CollectionView> {
        self.inner.borrow().core.collection(id)?;
        Some(CollectionView { id, inner: Rc::clone(&self.inner) })
    }

    /// The id of the room's root node, once the server set one.
    #[wasm_bindgen(getter, js_name = rootId)]
    pub fn root_id(&self) -> Option<i32> {
        self.inner.borrow().core.root()
    }

    pub fn entity(&self, id: i32) -> Option<EntityView> {
        let b = self.inner.borrow();
        if b.core.entity_ids().contains(&id) {
            Some(EntityView {
                id,
                inner: Rc::clone(&self.inner),
            })
        } else {
            None
        }
    }

    #[wasm_bindgen(js_name = onAdd)]
    pub fn on_add(&self, cb: js_sys::Function, fire_existing: Option<bool>) {
        let existing = if fire_existing.unwrap_or(true) {
            self.inner.borrow().core.entity_ids().to_vec()
        } else {
            Vec::new()
        };
        Rc::make_mut(&mut self.inner.borrow_mut().add_listeners).push(cb.clone());
        for id in existing {
            let view = EntityView {
                id,
                inner: Rc::clone(&self.inner),
            };
            let _ = cb.call2(&JsValue::NULL, &JsValue::from(view), &JsValue::from(id));
        }
    }

    #[wasm_bindgen(js_name = onRemove)]
    pub fn on_remove(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().remove_listeners).push(cb);
    }
}

#[wasm_bindgen]
impl Prediction {
    /// Send this tick's command and apply it at once; its number, if sent. With a
    /// world-aware module `world` (bytes or an object) overrides `options.world` for
    /// this command; the snapshot is frozen with it and replayed unchanged.
    pub fn command(&self, data: &[u8], world: JsValue) -> Result<Option<u32>, JsValue> {
        // Onto the newest server values first, without the new command.
        self.replay();
        let wants_world = matches!(&self.target, StepTarget::Wasm(w) if w.world.is_some());
        // Taken before anything is sent, so a bad world sends nothing.
        let frozen = if wants_world {
            let (expected, serv_time, tick) = {
                let mut inner = self.inner.borrow_mut();
                let tick = inner.core.state_time().map(|(t, _)| t);
                (inner.core.last_command() + 1, inner.core.server_time(now_ms()), tick)
            };
            let snapshot = if world.is_undefined() || world.is_null() {
                match &self.world_fn {
                    Some(f) => {
                        let ctx = js_sys::Object::new();
                        let set = |k: &str, v: JsValue| {
                            let _ = crate::js::set(&ctx, k, &v);
                        };
                        set("seq", expected.into());
                        set("entity", self.entity_id.into());
                        set("serverTime", serv_time.map_or(JsValue::UNDEFINED, JsValue::from_f64));
                        set("tick", tick.map_or(JsValue::UNDEFINED, JsValue::from));
                        f.call1(&JsValue::NULL, &ctx)?
                    }
                    None => JsValue::UNDEFINED,
                }
            } else {
                world
            };
            if snapshot.is_undefined() {
                None
            } else if let StepTarget::Wasm(WasmStep { world: Some(w), .. }) = &self.target {
                Some(crate::world::encode_world(&w.schema, &snapshot)?)
            } else {
                None
            }
        } else {
            None
        };
        let seq = {
            let mut inner = self.inner.borrow_mut();
            if inner.core.session.is_holding() {
                return Ok(None);
            }
            let open = inner
                .ws
                .as_ref()
                .is_some_and(|ws| ws.is_open());
            if !open {
                return Ok(None);
            }
            let Some(frame) = inner.core.command_with_ctx(data, frozen.as_deref().unwrap_or(&[]))
            else {
                return Ok(None);
            };
            if let Some(ws) = inner.ws.as_ref() {
                ws.send(&frame);
            }
            inner.core.last_command()
        };
        // Apply the new command on the prediction at once.
        let predicted = self.inner.borrow().core.predicted().map(<[f32]>::to_vec);
        if let Some(mut values) = predicted {
            self.step(&mut values, data, frozen.as_deref());
            self.inner.borrow_mut().core.set_predicted(&values);
        }
        Ok(Some(seq))
    }

    /// The predicted field names in `view()` slot order: the module's own (`cyg_fields`) when
    /// `predictWasm` was given none.
    #[wasm_bindgen(getter)]
    pub fn fields(&self) -> Vec<String> {
        self.fields.clone()
    }

    /// Commands whose frozen world is still held (until the server answers them).
    #[wasm_bindgen(getter, js_name = pendingWorlds)]
    pub fn pending_worlds(&self) -> u32 {
        self.inner
            .borrow()
            .core
            .pending_commands_ctx()
            .filter(|(_, _, ctx)| !ctx.is_empty())
            .count() as u32
    }

    pub fn view(&self, dt_sec: Option<f32>, correction_rate: Option<f32>) -> js_sys::Float32Array {
        // Rebuild from the server's newest answer first, as `cyg.js` does.
        self.replay();
        let mut inner = self.inner.borrow_mut();
        let mut buf = std::mem::take(&mut inner.pred_scratch);
        buf.clear();
        inner.core.prediction_view(
            dt_sec.unwrap_or(1.0 / 60.0),
            correction_rate.unwrap_or(12.0),
            &mut buf,
        );
        let arr = js_sys::Float32Array::from(buf.as_slice());
        inner.pred_scratch = buf;
        arr
    }

    fn step(&self, vals: &mut [f32], cmd: &[u8], ctx: Option<&[u8]>) {
        let eid = self.entity_id;
        match &self.target {
            StepTarget::Js(step_fn) => {
                let arr = js_sys::Float32Array::from(&*vals);
                let cmd_u8 = js_sys::Uint8Array::from(cmd);
                let _ = step_fn.call3(&JsValue::NULL, &arr, &cmd_u8, &JsValue::from(eid));
                arr.copy_to(vals);
            }
            StepTarget::Wasm(wasm) => wasm.call(vals, cmd, ctx.filter(|c| !c.is_empty()), eid),
        }
    }

    fn replay(&self) {
        self.inner.borrow_mut().core.replay_prediction_ctx(|vals, cmd, ctx| {
            self.step(vals, cmd, Some(ctx));
        });
    }
}
