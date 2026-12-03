//! Matchmaking HTTP `Client` for `cyg-web`.

use cyg_client::matchmake::{matchmake_path, reconnect_room_id, seat_url};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestInit, Response};

use crate::link::{RtcSetup, TransportMode};
use crate::lobby::Lobby;
use crate::room::Room;

/// An `Error` as `cyg.js` raises it: `matchmake failed (status): body`, with `.status`.
pub(crate) fn matchmake_error(status: u16, body: &str) -> JsValue {
    let err = js_sys::Error::new(&format!("matchmake failed ({status}): {body}"));
    let _ = crate::js::set(&err, "status", &JsValue::from_f64(f64::from(status)));
    err.into()
}

/// WebSocket URL for a seat reservation `{ wsPort, wsPath, seatToken }`, as `cyg.js`'s `seatWsUrl`.
#[wasm_bindgen(js_name = seatWsUrl)]
pub fn seat_ws_url(base_ws_url: &str, seat: JsValue) -> Result<String, JsValue> {
    let get = |k: &str| crate::js::get(&seat, k);
    let port = crate::js::number(&seat, "wsPort");
    let path = get("wsPath").as_string().unwrap_or_default();
    let port = if port.is_finite() && (0.0..=65535.0).contains(&port) { port as u16 } else { 0 };
    if seat.is_falsy() || (port == 0 && path.is_empty()) {
        return Ok(base_ws_url.to_owned());
    }
    let token = get("seatToken").as_string().unwrap_or_default();
    seat_url(base_ws_url, port, &path, &token)
        .ok_or_else(|| JsValue::from_str(&format!("invalid seat reservation for {base_ws_url}")))
}

struct SeatReservation {
    room_id: String,
    port: u16,
    path: String,
    seat_token: String,
    /// URL of the prediction wasm the server announced (`predictWasm`), if any.
    predict_wasm: Option<String>,
}

impl SeatReservation {
    fn parse(text: &str) -> Result<Self, JsValue> {
        let obj = js_sys::JSON::parse(text)?;
        Self::from_js(&obj)
    }

    fn from_js(obj: &JsValue) -> Result<Self, JsValue> {
        if let Some(s) = obj.as_string() {
            return Self::parse(&s);
        }
        let get_str = |k: &str| -> String {
            crate::js::get(obj, k).as_string()
                .unwrap_or_default()
        };
        let room_id = get_str("roomId");
        if room_id.is_empty() {
            return Err(JsValue::from_str("missing roomId in reservation"));
        }
        let port = crate::js::number(obj, "wsPort");
        let port = if (0.0..=65535.0).contains(&port) { port as u16 } else { 0 };
        Ok(Self {
            room_id,
            port,
            path: get_str("wsPath"),
            seat_token: get_str("seatToken"),
            predict_wasm: Some(get_str("predictWasm")).filter(|s| !s.is_empty()),
        })
    }
}

#[wasm_bindgen]
pub struct Client {
    base_url: String,
    auth_token: Option<String>,
    transport: TransportMode,
    ice_servers: Vec<String>,
}

#[wasm_bindgen]
impl Client {
    #[wasm_bindgen(constructor)]
    pub fn new(base_url: String) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            auth_token: None,
            transport: TransportMode::Auto,
            ice_servers: Vec::new(),
        }
    }

    /// `"auto"` (default: WebRTC data channels, falling back to the WebSocket), `"webrtc"` (no
    /// fallback) or `"ws"`. A reconnect after a drop always uses the WebSocket.
    #[wasm_bindgen(js_name = setTransport)]
    pub fn set_transport(&mut self, mode: &str) -> Result<(), JsValue> {
        self.transport = TransportMode::parse(mode)
            .ok_or_else(|| JsValue::from_str("transport must be \"auto\", \"webrtc\" or \"ws\""))?;
        Ok(())
    }

    #[wasm_bindgen(getter)]
    pub fn transport(&self) -> String {
        match self.transport {
            TransportMode::Auto => "auto",
            TransportMode::WebRtc => "webrtc",
            TransportMode::Ws => "ws",
        }
        .to_owned()
    }

    /// STUN/TURN URLs for WebRTC (none by default: host candidates only).
    #[wasm_bindgen(js_name = setIceServers)]
    pub fn set_ice_servers(&mut self, urls: Vec<String>) {
        self.ice_servers = urls;
    }

    #[wasm_bindgen(js_name = setAuthToken)]
    pub fn set_auth_token(&mut self, token: Option<String>) {
        self.auth_token = token;
    }

    #[wasm_bindgen(js_name = joinOrCreate)]
    pub async fn join_or_create(
        &self,
        room_name: String,
        options_json: Option<String>,
    ) -> Result<Room, JsValue> {
        self.matchmake("joinOrCreate", &room_name, options_json).await
    }

    pub async fn create(
        &self,
        room_name: String,
        options_json: Option<String>,
    ) -> Result<Room, JsValue> {
        self.matchmake("create", &room_name, options_json).await
    }

    pub async fn join(
        &self,
        room_name: String,
        options_json: Option<String>,
    ) -> Result<Room, JsValue> {
        self.matchmake("join", &room_name, options_json).await
    }

    #[wasm_bindgen(js_name = joinById)]
    pub async fn join_by_id(
        &self,
        room_id: String,
        options_json: Option<String>,
    ) -> Result<Room, JsValue> {
        self.matchmake("joinById", &room_id, options_json).await
    }

    #[wasm_bindgen(js_name = consumeSeatReservation)]
    pub async fn consume_seat_reservation(&self, reservation: JsValue) -> Result<Room, JsValue> {
        let res = SeatReservation::from_js(&reservation)?;
        let ws_url = seat_url(&self.ws_base(), res.port, &res.path, &res.seat_token)
            .ok_or_else(|| JsValue::from_str("could not build seat WebSocket URL"))?;
        let rtc = self.rtc_setup(&res.seat_token);
        let room = Room::connect(res.room_id, ws_url, rtc).await?;
        room.inner.borrow_mut().predict_wasm = res.predict_wasm;
        Ok(room)
    }

    #[wasm_bindgen(js_name = getAvailableRooms)]
    pub async fn get_available_rooms(&self, room_name: Option<String>) -> Result<JsValue, JsValue> {
        let url = match room_name.filter(|s| !s.is_empty()) {
            Some(kind) => format!(
                "{}/matchmake/rooms?type={}",
                self.base_url,
                js_sys::encode_uri_component(&kind)
            ),
            None => format!("{}/matchmake/rooms", self.base_url),
        };
        let text = self.fetch_text("GET", &url, None).await?;
        js_sys::JSON::parse(&text)
    }

    #[wasm_bindgen(js_name = joinLobby)]
    pub async fn join_lobby(
        &self,
        room_name: Option<String>,
        options_json: Option<String>,
    ) -> Result<Lobby, JsValue> {
        let name = room_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "lobby".to_owned());
        let (room_id, ws_url, _, _) = self.reserve_seat("joinOrCreate", &name, options_json).await?;
        Lobby::connect(room_id, ws_url).await
    }

    pub async fn reconnect(&self, reconnection_token: String) -> Result<Room, JsValue> {
        let room_id = reconnect_room_id(&reconnection_token)
            .ok_or_else(|| JsValue::from_str("invalid reconnection token"))?;
        Room::connect(room_id, reconnection_token, None).await
    }
}

impl Client {
    fn rtc_setup(&self, seat_token: &str) -> Option<RtcSetup> {
        (self.transport != TransportMode::Ws && !seat_token.is_empty()).then(|| RtcSetup {
            mode: self.transport,
            signal_base: self.ws_base(),
            seat_token: seat_token.to_owned(),
            ice_servers: self.ice_servers.clone(),
        })
    }

    fn ws_base(&self) -> String {
        if let Some(rest) = self.base_url.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.base_url.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            self.base_url.clone()
        }
    }

    async fn fetch_text(
        &self,
        method: &str,
        url: &str,
        body: Option<String>,
    ) -> Result<String, JsValue> {
        let init = RequestInit::new();
        init.set_method(method);
        let headers = Headers::new()?;
        if let Some(body_str) = body {
            headers.set("Content-Type", "application/json")?;
            init.set_body(&JsValue::from_str(&body_str));
        }
        if let Some(tok) = &self.auth_token {
            headers.set("Authorization", &format!("Bearer {tok}"))?;
        }
        init.set_headers(&headers);

        let req = Request::new_with_str_and_init(url, &init)?;
        let global = js_sys::global();
        let fetch_fn: js_sys::Function =
            js_sys::Reflect::get(&global, &"fetch".into())?.dyn_into()?;
        let resp_val = JsFuture::from(
            fetch_fn
                .call1(&global, &req)?
                .dyn_into::<js_sys::Promise>()?,
        )
        .await?;
        let resp: Response = resp_val.dyn_into()?;
        if !resp.ok() {
            let status = resp.status();
            let body = match resp.text() {
                Ok(p) => JsFuture::from(p).await.ok().and_then(|v| v.as_string()),
                Err(_) => None,
            };
            return Err(matchmake_error(status, body.as_deref().unwrap_or("")));
        }
        let text_val = JsFuture::from(resp.text()?).await?;
        text_val
            .as_string()
            .ok_or_else(|| JsValue::from_str("invalid matchmaking response"))
    }

    async fn reserve_seat(
        &self,
        method: &str,
        name: &str,
        options_json: Option<String>,
    ) -> Result<(String, String, String, Option<String>), JsValue> {
        let path = matchmake_path(method, name)
            .ok_or_else(|| JsValue::from_str("invalid room name"))?;
        let url = format!("{}{}", self.base_url, path);
        let text = self
            .fetch_text("POST", &url, Some(options_json.unwrap_or_else(|| "{}".to_owned())))
            .await?;
        let res = SeatReservation::parse(&text)?;
        let ws_url = seat_url(&self.ws_base(), res.port, &res.path, &res.seat_token)
            .ok_or_else(|| JsValue::from_str("could not build seat WebSocket URL"))?;
        Ok((res.room_id, ws_url, res.seat_token, res.predict_wasm))
    }

    async fn matchmake(
        &self,
        method: &str,
        name: &str,
        options_json: Option<String>,
    ) -> Result<Room, JsValue> {
        let (room_id, ws_url, token, predict_wasm) = self.reserve_seat(method, name, options_json).await?;
        let rtc = self.rtc_setup(&token);
        let room = Room::connect(room_id, ws_url, rtc).await?;
        room.inner.borrow_mut().predict_wasm = predict_wasm;
        Ok(room)
    }
}
