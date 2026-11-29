//! Hot-path `RoomState`, `EntityView`, and `Prediction` wrappers for `cyg-web`.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::WebSocket;

use crate::room::RoomInner;

pub(crate) struct WasmStep {
    pub(crate) memory: js_sys::WebAssembly::Memory,
    pub(crate) vals_buf: js_sys::Function,
    pub(crate) cmd_buf: js_sys::Function,
    pub(crate) step_fn: js_sys::Function,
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
        Ok(Self {
            memory,
            vals_buf,
            cmd_buf,
            step_fn,
        })
    }

    pub(crate) fn read_fields(instance: &JsValue) -> Result<Option<Vec<String>>, JsValue> {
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
            js_sys::Reflect::get(&exports, &"cyg_fields_ptr".into())
                .and_then(|v| v.dyn_into::<js_sys::Function>()),
            js_sys::Reflect::get(&exports, &"cyg_fields_len".into())
                .and_then(|v| v.dyn_into::<js_sys::Function>()),
        ) {
            ptr = ptr_fn.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
            len = len_fn.call0(&JsValue::NULL)?.as_f64().unwrap_or(0.0) as u32;
        } else if let Ok(fields_fn) = js_sys::Reflect::get(&exports, &"cyg_fields".into())
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let packed = fields_fn.call0(&JsValue::NULL)?;
            if let Ok(bi) = packed.clone().dyn_into::<js_sys::BigInt>() {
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
            .map_err(|_| JsValue::from_str("cyg_fields is not valid UTF-8"))?;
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

    fn call(&self, vals: &mut [f32], cmd: &[u8], entity_id: i32) {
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

        let buf = self.memory.buffer();
        let vview = js_sys::Float32Array::new_with_byte_offset_and_length(&buf, vptr, vlen);
        vview.copy_from(vals);
        let cview = js_sys::Uint8Array::new_with_byte_offset_and_length(&buf, cptr, clen);
        cview.copy_from(cmd);

        if self
            .step_fn
            .call3(
                &JsValue::NULL,
                &JsValue::from(vlen),
                &JsValue::from(clen),
                &JsValue::from(entity_id),
            )
            .is_err()
        {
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
}

#[wasm_bindgen]
impl EntityView {
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> i32 {
        self.id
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
    pub fn command(&self, data: &[u8]) -> Option<u32> {
        let seq = {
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
        };
        self.replay();
        seq
    }

    pub fn view(&self, dt_sec: Option<f32>, correction_rate: Option<f32>) -> js_sys::Float32Array {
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

    fn replay(&self) {
        let eid = self.entity_id;
        match &self.target {
            StepTarget::Js(step_fn) => {
                self.inner.borrow_mut().core.replay_prediction(|vals, cmd| {
                    let arr = js_sys::Float32Array::from(&*vals);
                    let cmd_u8 = js_sys::Uint8Array::from(cmd);
                    let _ = step_fn.call3(&JsValue::NULL, &arr, &cmd_u8, &JsValue::from(eid));
                    arr.copy_to(vals);
                });
            }
            StepTarget::Wasm(wasm) => {
                self.inner.borrow_mut().core.replay_prediction(|vals, cmd| {
                    wasm.call(vals, cmd, eid);
                });
            }
        }
    }
}
