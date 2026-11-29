//! Colyseus-style `Lobby` helper wrapping a `"lobby"` [`Room`] and tracking live room listings
//! from `"rooms"`, `"+"`, and `"-"` messages.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::room::Room;

struct LobbyInner {
    listings: BTreeMap<String, JsValue>,
    rooms_cbs: Rc<Vec<js_sys::Function>>,
    add_cbs: Rc<Vec<js_sys::Function>>,
    update_cbs: Rc<Vec<js_sys::Function>>,
    remove_cbs: Rc<Vec<js_sys::Function>>,
    _closures: Vec<JsValue>,
}

#[wasm_bindgen]
pub struct Lobby {
    room: Room,
    inner: Rc<RefCell<LobbyInner>>,
}

impl Lobby {
    pub(crate) async fn connect(room_id: String, ws_url: String) -> Result<Self, JsValue> {
        let inner = Rc::new(RefCell::new(LobbyInner {
            listings: BTreeMap::new(),
            rooms_cbs: Rc::new(Vec::new()),
            add_cbs: Rc::new(Vec::new()),
            update_cbs: Rc::new(Vec::new()),
            remove_cbs: Rc::new(Vec::new()),
            _closures: Vec::new(),
        }));

        let room = Room::connect_with(room_id, ws_url, |room| {
            Self::attach(room, &inner);
        })
        .await?;
        Ok(Self { room, inner })
    }

    fn attach(room: &Room, inner: &Rc<RefCell<LobbyInner>>) {

        // Initial snapshot: `"rooms"` -> RoomListing[]
        let weak_rooms = Rc::downgrade(&inner);
        let on_rooms = Closure::<dyn FnMut(JsValue)>::new(move |val: JsValue| {
            let Some(cell) = weak_rooms.upgrade() else {
                return;
            };
            let arr: js_sys::Array = if val.is_instance_of::<js_sys::Array>() {
                val.unchecked_into()
            } else {
                js_sys::Array::new()
            };
            let cbs = {
                let mut b = cell.borrow_mut();
                b.listings.clear();
                for item in arr.iter() {
                    if let Some(id) = listing_id(&item) {
                        b.listings.insert(id, item);
                    }
                }
                Rc::clone(&b.rooms_cbs)
            };
            for cb in cbs.iter() {
                let _ = cb.call1(&JsValue::NULL, &arr);
            }
        });
        room.on_message(
            "rooms".to_owned(),
            on_rooms.as_ref().unchecked_ref::<js_sys::Function>().clone(),
        );

        // Delta add/update: `"+"` -> RoomListing
        let weak_plus = Rc::downgrade(&inner);
        let on_plus = Closure::<dyn FnMut(JsValue)>::new(move |item: JsValue| {
            let Some(cell) = weak_plus.upgrade() else {
                return;
            };
            let Some(id) = listing_id(&item) else {
                return;
            };
            let (is_new, cbs) = {
                let mut b = cell.borrow_mut();
                let is_new = b.listings.insert(id.clone(), item.clone()).is_none();
                let cbs = if is_new {
                    Rc::clone(&b.add_cbs)
                } else {
                    Rc::clone(&b.update_cbs)
                };
                (is_new, cbs)
            };
            let _ = is_new;
            let id_js = JsValue::from_str(&id);
            for cb in cbs.iter() {
                let _ = cb.call2(&JsValue::NULL, &id_js, &item);
            }
        });
        room.on_message(
            "+".to_owned(),
            on_plus.as_ref().unchecked_ref::<js_sys::Function>().clone(),
        );

        // Delta remove: `"-"` -> roomId string
        let weak_minus = Rc::downgrade(&inner);
        let on_minus = Closure::<dyn FnMut(JsValue)>::new(move |val: JsValue| {
            let Some(cell) = weak_minus.upgrade() else {
                return;
            };
            let Some(id) = val.as_string() else {
                return;
            };
            let (existed, cbs) = {
                let mut b = cell.borrow_mut();
                let existed = b.listings.remove(&id).is_some();
                (existed, Rc::clone(&b.remove_cbs))
            };
            if existed {
                let id_js = JsValue::from_str(&id);
                for cb in cbs.iter() {
                    let _ = cb.call1(&JsValue::NULL, &id_js);
                }
            }
        });
        room.on_message(
            "-".to_owned(),
            on_minus.as_ref().unchecked_ref::<js_sys::Function>().clone(),
        );

        {
            let mut b = inner.borrow_mut();
            b._closures.push(on_rooms.into_js_value());
            b._closures.push(on_plus.into_js_value());
            b._closures.push(on_minus.into_js_value());
        }
    }
}

#[wasm_bindgen]
impl Lobby {
    #[wasm_bindgen(getter, js_name = roomId)]
    pub fn room_id(&self) -> String {
        self.room.room_id()
    }

    #[wasm_bindgen(getter)]
    pub fn rooms(&self) -> js_sys::Array {
        let arr = js_sys::Array::new();
        for v in self.inner.borrow().listings.values() {
            arr.push(v);
        }
        arr
    }

    #[wasm_bindgen(js_name = onRooms)]
    pub fn on_rooms(&self, cb: js_sys::Function) {
        let existing = self.rooms();
        Rc::make_mut(&mut self.inner.borrow_mut().rooms_cbs).push(cb.clone());
        if existing.length() > 0 {
            let _ = cb.call1(&JsValue::NULL, &existing);
        }
    }

    #[wasm_bindgen(js_name = onAdd)]
    pub fn on_add(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().add_cbs).push(cb);
    }

    #[wasm_bindgen(js_name = onUpdate)]
    pub fn on_update(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().update_cbs).push(cb);
    }

    #[wasm_bindgen(js_name = onRemove)]
    pub fn on_remove(&self, cb: js_sys::Function) {
        Rc::make_mut(&mut self.inner.borrow_mut().remove_cbs).push(cb);
    }

    #[wasm_bindgen(js_name = onDrop)]
    pub fn on_drop(&self, cb: js_sys::Function) -> js_sys::Function {
        self.room.on_drop(cb)
    }

    #[wasm_bindgen(js_name = onReconnect)]
    pub fn on_reconnect(&self, cb: js_sys::Function) -> js_sys::Function {
        self.room.on_reconnect(cb)
    }

    #[wasm_bindgen(js_name = onLeave)]
    pub fn on_leave(&self, cb: js_sys::Function) -> js_sys::Function {
        self.room.on_leave(cb)
    }

    pub fn leave(&self, consented: Option<bool>) {
        self.room.leave(consented);
    }
}

fn listing_id(item: &JsValue) -> Option<String> {
    js_sys::Reflect::get(item, &"id".into())
        .ok()
        .and_then(|v| v.as_string())
        .or_else(|| {
            js_sys::Reflect::get(item, &"roomId".into())
                .ok()
                .and_then(|v| v.as_string())
        })
}
