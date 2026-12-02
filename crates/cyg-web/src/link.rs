//! The room's connection: a game `WebSocket`, or a WebRTC peer with a reliable ordered and an
//! unreliable unordered `RTCDataChannel` (signalled through the server's `/ws/{room}/{peer}`).

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    MessageEvent, RtcConfiguration, RtcDataChannel, RtcDataChannelInit,
    RtcDataChannelState, RtcDataChannelType, RtcPeerConnection, RtcPeerConnectionIceEvent, RtcPeerConnectionState,
    RtcSdpType, RtcSessionDescriptionInit, WebSocket,
};

/// How a room reaches the server.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TransportMode {
    /// WebRTC data channels when the browser has them, the WebSocket if they cannot be set up.
    Auto,
    /// WebRTC only: a join that cannot set it up fails.
    WebRtc,
    /// The game WebSocket only.
    Ws,
}

impl TransportMode {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(Self::Auto),
            "webrtc" | "rtc" => Some(Self::WebRtc),
            "ws" | "websocket" => Some(Self::Ws),
            _ => None,
        }
    }
}

/// Everything a room needs to try WebRTC.
#[derive(Clone)]
pub(crate) struct RtcSetup {
    pub mode: TransportMode,
    /// `ws(s)://host:port` of the HTTP/signaling server.
    pub signal_base: String,
    pub seat_token: String,
    pub ice_servers: Vec<String>,
}

pub(crate) enum Link {
    Ws(WebSocket),
    Rtc(RtcLink),
}

/// Bit 0 of the frame header's flags byte: the frame must arrive, in order.
fn is_reliable(frame: &[u8]) -> bool {
    frame.get(1).is_some_and(|f| f & 1 != 0)
}

impl Link {
    pub(crate) fn is_open(&self) -> bool {
        match self {
            Self::Ws(ws) => ws.ready_state() == WebSocket::OPEN,
            Self::Rtc(rtc) => rtc.is_open(),
        }
    }

    pub(crate) fn send(&self, frame: &[u8]) {
        match self {
            Self::Ws(ws) => {
                let _ = ws.send_with_u8_array(frame);
            }
            Self::Rtc(rtc) => rtc.send(frame),
        }
    }

    pub(crate) fn close(&self, code: Option<u16>) {
        match self {
            Self::Ws(ws) => {
                let _ = match code {
                    Some(code) => ws.close_with_code(code),
                    None => ws.close(),
                };
            }
            Self::Rtc(rtc) => rtc.close(),
        }
    }

    /// Close without any event reaching this page afterwards: a page in the back/forward cache is evicted
    /// the moment a handler would have to run in it.
    pub(crate) fn close_silently(&self) {
        if let Self::Ws(ws) = self {
            ws.set_onopen(None);
            ws.set_onmessage(None);
            ws.set_onerror(None);
            ws.set_onclose(None);
        }
        self.close(None);
    }

    pub(crate) fn is_rtc(&self) -> bool {
        matches!(self, Self::Rtc(_))
    }
}

pub(crate) struct RtcLink {
    pc: RtcPeerConnection,
    reliable: RtcDataChannel,
    unreliable: RtcDataChannel,
    _keep: Vec<Box<dyn Any>>,
}

impl Drop for RtcLink {
    fn drop(&mut self) {
        self.close();
    }
}

impl RtcLink {
    fn is_open(&self) -> bool {
        self.reliable.ready_state() == RtcDataChannelState::Open
    }

    pub(crate) fn send(&self, frame: &[u8]) {
        if is_reliable(frame) {
            let _ = self.reliable.send_with_u8_array(frame);
        } else if self.unreliable.ready_state() == RtcDataChannelState::Open {
            let _ = self.unreliable.send_with_u8_array(frame);
        } else {
            let _ = self.reliable.send_with_u8_array(frame);
        }
    }

    fn close(&self) {
        for ch in [&self.reliable, &self.unreliable] {
            ch.set_onmessage(None);
            ch.set_onclose(None);
            ch.set_onerror(None);
            ch.close();
        }
        self.pc.set_onconnectionstatechange(None);
        self.pc.close();
    }

    /// Whether this environment has `RTCPeerConnection`.
    pub(crate) fn supported() -> bool {
        js_sys::Reflect::has(&js_sys::global(), &"RTCPeerConnection".into()).unwrap_or(false)
    }

    /// Connect: offer over signaling, answer back, both data channels open. `on_packet` gets every
    /// datagram and whether it came on the reliable channel; `on_close` is called once if the connection later goes down.
    pub(crate) async fn open(
        setup: &RtcSetup,
        room_id: &str,
        timeout_ms: i32,
        on_packet: Rc<dyn Fn(Vec<u8>, bool)>,
        on_close: Rc<dyn Fn()>,
    ) -> Result<Self, JsValue> {
        if !Self::supported() {
            return Err(JsValue::from_str("RTCPeerConnection is not available"));
        }
        let mut keep: Vec<Box<dyn Any>> = Vec::new();
        let config = RtcConfiguration::new();
        if !setup.ice_servers.is_empty() {
            let servers = js_sys::Array::new();
            let entry = js_sys::Object::new();
            let urls: js_sys::Array = setup.ice_servers.iter().map(|u| JsValue::from_str(u)).collect();
            crate::js::set(&entry, "urls", &urls);
            servers.push(&entry);
            config.set_ice_servers(&servers);
        }
        let pc = RtcPeerConnection::new_with_configuration(&config)?;

        let reliable = pc.create_data_channel("reliable");
        let init = RtcDataChannelInit::new();
        init.set_ordered(false);
        init.set_max_retransmits(0);
        let unreliable = pc.create_data_channel_with_data_channel_dict("unreliable", &init);
        for ch in [&reliable, &unreliable] {
            ch.set_binary_type(RtcDataChannelType::Arraybuffer);
        }
        let link_dead = Rc::new(Cell::new(false));

        // Channel opens, resolved for the awaits below.
        let opened = js_sys::Promise::new(&mut |resolve, reject| {
            let rej = reject;
            let on_open = Closure::<dyn FnMut()>::new(move || {
                let _ = resolve.call0(&JsValue::NULL);
            });
            reliable.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            keep.push(Box::new(on_open));
            let on_err = Closure::<dyn FnMut()>::new(move || {
                let _ = rej.call1(&JsValue::NULL, &JsValue::from_str("data channel closed during setup"));
            });
            reliable.set_onclose(Some(on_err.as_ref().unchecked_ref()));
            keep.push(Box::new(on_err));
        });

        let result = Self::negotiate(&pc, setup, room_id, timeout_ms, &opened).await;
        if let Err(e) = result {
            for ch in [&reliable, &unreliable] {
                ch.set_onopen(None);
                ch.set_onclose(None);
            }
            pc.close();
            return Err(e);
        }

        // From here on packets and closes go to the room.
        for (ch, in_order) in [(&reliable, true), (&unreliable, false)] {
            let on_packet = Rc::clone(&on_packet);
            let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
                let data = ev.data();
                if let Some(ab) = data.dyn_ref::<js_sys::ArrayBuffer>() {
                    on_packet(js_sys::Uint8Array::new(ab).to_vec(), in_order);
                } else if let Some(u8arr) = data.dyn_ref::<js_sys::Uint8Array>() {
                    on_packet(u8arr.to_vec(), in_order);
                }
            });
            ch.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
            keep.push(Box::new(onmessage));
        }
        let fire_close = {
            let dead = Rc::clone(&link_dead);
            Rc::new(move || {
                if !dead.replace(true) {
                    on_close();
                }
            })
        };
        let close_cb = Rc::clone(&fire_close);
        let onclose = Closure::<dyn FnMut()>::new(move || close_cb());
        reliable.set_onclose(Some(onclose.as_ref().unchecked_ref()));
        keep.push(Box::new(onclose));
        let state_pc = pc.clone();
        let state_cb = Rc::clone(&fire_close);
        let onstate = Closure::<dyn FnMut()>::new(move || {
            if matches!(
                state_pc.connection_state(),
                RtcPeerConnectionState::Failed | RtcPeerConnectionState::Closed
            ) {
                state_cb();
            }
        });
        pc.set_onconnectionstatechange(Some(onstate.as_ref().unchecked_ref()));
        keep.push(Box::new(onstate));
        keep.push(Box::new(link_dead));

        Ok(Self { pc, reliable, unreliable, _keep: keep })
    }

    async fn negotiate(
        pc: &RtcPeerConnection,
        setup: &RtcSetup,
        room_id: &str,
        timeout_ms: i32,
        opened: &js_sys::Promise,
    ) -> Result<(), JsValue> {
        let peer_id = format!("cyg{:x}{:x}", js_sys::Date::now() as u64, (js_sys::Math::random() * 1e9) as u64);
        let url = format!(
            "{}/ws/{}/{}?token={}",
            setup.signal_base.trim_end_matches('/'),
            js_sys::encode_uri_component(room_id),
            js_sys::encode_uri_component(&peer_id),
            js_sys::encode_uri_component(&setup.seat_token),
        );
        let signaling = Signaling::connect(&url).await?;

        // Trickle ICE: the offer goes out at once and every candidate follows as it is gathered
        // (waiting for gathering to finish can take seconds on a multi-homed machine).
        let ice_ws = signaling.ws.clone();
        let ice_peer = peer_id.clone();
        let gathered = Rc::new(Cell::new(0u32));
        let gathered_in = Rc::clone(&gathered);
        let on_candidate = Closure::<dyn FnMut(RtcPeerConnectionIceEvent)>::new(
            move |ev: RtcPeerConnectionIceEvent| {
                let Some(c) = ev.candidate() else { return };
                let text = c.candidate();
                if text.is_empty() {
                    return;
                }
                gathered_in.set(gathered_in.get() + 1);
                let msg = js_sys::Object::new();
                crate::js::set(&msg, "type", &"ice".into());
                crate::js::set(&msg, "from", &JsValue::from_str(&ice_peer));
                crate::js::set(&msg, "to", &"server".into());
                crate::js::set(&msg, "candidate", &JsValue::from_str(&text));
                if let Some(mid) = c.sdp_mid() {
                    crate::js::set(&msg, "sdp_mid", &JsValue::from_str(&mid));
                }
                if let Some(index) = c.sdp_m_line_index() {
                    crate::js::set(&msg, "sdp_mline_index", &JsValue::from(index));
                }
                if let Ok(json) = js_sys::JSON::stringify(&msg) {
                    let _ = ice_ws.send_with_str(&json.as_string().unwrap_or_default());
                }
            },
        );
        pc.set_onicecandidate(Some(on_candidate.as_ref().unchecked_ref()));

        // A host with no usable network interface (loopback only) gathers no candidate at all and Chrome never
        // reports gathering as complete: the data channel can never open, so give up after `CANDIDATE_WAIT_MS`
        // without a candidate instead of waiting out `timeout_ms` before the WebSocket takes over.
        let no_candidates = candidate_deadline(CANDIDATE_WAIT_MS, gathered);
        let swallow = Closure::<dyn FnMut(JsValue)>::new(|_: JsValue| {});
        let _ = no_candidates.catch(&swallow); // not awaited until the race below
        swallow.forget();

        let offer: RtcSessionDescriptionInit = JsFuture::from(pc.create_offer()).await?.unchecked_into();
        JsFuture::from(pc.set_local_description(&offer)).await?;
        let local_sdp = pc
            .local_description()
            .map(|d| d.sdp())
            .ok_or_else(|| JsValue::from_str("no local description"))?;
        let msg = js_sys::Object::new();
        crate::js::set(&msg, "type", &"offer".into());
        crate::js::set(&msg, "from", &JsValue::from_str(&peer_id));
        crate::js::set(&msg, "to", &"server".into());
        crate::js::set(&msg, "sdp", &JsValue::from_str(&local_sdp));
        signaling.send(&js_sys::JSON::stringify(&msg)?.as_string().unwrap_or_default())?;

        let answer_sdp = signaling.next_answer(timeout_ms).await?;
        let answer = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
        answer.set_sdp(&answer_sdp);
        JsFuture::from(pc.set_remote_description(&answer)).await?;

        let raced = JsFuture::from(js_sys::Promise::race(&js_sys::Array::of3(
            opened,
            &deadline(timeout_ms, "WebRTC data channel did not open in time"),
            &no_candidates,
        )))
        .await;
        signaling.close();
        pc.set_onicecandidate(None);
        drop(on_candidate);
        raced.map(|_| ())
    }
}

/// How long a data-channel setup waits for its first local ICE candidate. A browser gathers its host
/// candidates within milliseconds; none after this long means there is no usable network interface.
const CANDIDATE_WAIT_MS: i32 = 500;

/// A promise that rejects after `ms` if no candidate was gathered by then (`gathered` is still 0), and
/// otherwise never settles.
fn candidate_deadline(ms: i32, gathered: Rc<Cell<u32>>) -> js_sys::Promise {
    js_sys::Promise::new(&mut |_, reject| {
        let global = js_sys::global();
        let gathered = Rc::clone(&gathered);
        let cb = Closure::once_into_js(move || {
            if gathered.get() == 0 {
                let _ = reject.call1(
                    &JsValue::NULL,
                    &JsValue::from_str("no ICE candidates (no usable network interface)"),
                );
            }
        });
        if let Ok(f) = js_sys::Reflect::get(&global, &"setTimeout".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
        {
            let _ = f.call2(&global, &cb, &JsValue::from(ms));
        }
    })
}

/// A promise that rejects with `message` after `ms`.
fn deadline(ms: i32, message: &str) -> js_sys::Promise {
    let message = JsValue::from_str(message);
    js_sys::Promise::new(&mut |_, reject| {
        let global = js_sys::global();
        let msg = message.clone();
        let cb = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::NULL, &msg);
        });
        if let Ok(f) = js_sys::Reflect::get(&global, &"setTimeout".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
        {
            let _ = f.call2(&global, &cb, &JsValue::from(ms));
        }
    })
}

/// The signaling socket: sends the offer, waits for the `answer` (or an `error`).
struct Signaling {
    ws: WebSocket,
    answer: js_sys::Promise,
    _keep: Vec<Box<dyn Any>>,
}

impl Signaling {
    async fn connect(url: &str) -> Result<Self, JsValue> {
        let ws = WebSocket::new(url)?;
        let mut keep: Vec<Box<dyn Any>> = Vec::new();
        let ws2 = ws.clone();
        let open = js_sys::Promise::new(&mut |resolve, reject| {
            let on_open = Closure::<dyn FnMut()>::new(move || {
                let _ = resolve.call0(&JsValue::NULL);
            });
            ws2.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            keep.push(Box::new(on_open));
            let rej = reject;
            let on_err = Closure::<dyn FnMut()>::new(move || {
                let _ = rej.call1(&JsValue::NULL, &JsValue::from_str("signaling socket failed"));
            });
            ws2.set_onerror(Some(on_err.as_ref().unchecked_ref()));
            ws2.set_onclose(Some(on_err.as_ref().unchecked_ref()));
            keep.push(Box::new(on_err));
        });
        let ws3 = ws.clone();
        let answer = js_sys::Promise::new(&mut |resolve, reject| {
            let on_msg = Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
                let Some(text) = ev.data().as_string() else { return };
                let Ok(v) = js_sys::JSON::parse(&text) else { return };
                match crate::js::get(&v, "type").as_string().as_deref() {
                    Some("answer") => {
                        let _ = resolve.call1(&JsValue::NULL, &crate::js::get(&v, "sdp"));
                    }
                    Some("error") => {
                        let msg = crate::js::get(&v, "message").as_string().unwrap_or_default();
                        let _ = reject.call1(&JsValue::NULL, &JsValue::from_str(&format!("signaling: {msg}")));
                    }
                    _ => {}
                }
            });
            ws3.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
            keep.push(Box::new(on_msg));
        });
        // A rejection nobody awaits yet must not be reported as unhandled.
        let swallow = Closure::<dyn FnMut(JsValue)>::new(|_: JsValue| {});
        let _ = answer.catch(&swallow);
        swallow.forget();
        JsFuture::from(open).await?;
        Ok(Self { ws, answer, _keep: keep })
    }

    fn send(&self, text: &str) -> Result<(), JsValue> {
        self.ws.send_with_str(text)
    }

    async fn next_answer(&self, timeout_ms: i32) -> Result<String, JsValue> {
        let raced = JsFuture::from(js_sys::Promise::race(&js_sys::Array::of2(
            &self.answer,
            &deadline(timeout_ms, "no WebRTC answer from the server in time"),
        )))
        .await?;
        raced
            .as_string()
            .ok_or_else(|| JsValue::from_str("no WebRTC answer from the server"))
    }

    fn close(&self) {
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
    }
}
