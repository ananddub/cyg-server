//! Matchmaking addresses: which path to request and where a seat leads. The host
//! performs the HTTP requests and reads the JSON replies.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::{Url, form_urlencoded};

/// Characters left unescaped by `encodeURIComponent` (`A-Za-z0-9 - _ . ! ~ * ' ( )`).
const COMPONENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// `POST` path of a matchmaking call; `None` for an unknown method. `name` is a
/// room type, or a room id for `joinById`.
pub fn matchmake_path(method: &str, name: &str) -> Option<String> {
    matches!(method, "joinOrCreate" | "create" | "join" | "joinById")
        .then(|| format!("/matchmake/{method}/{}", utf8_percent_encode(name, COMPONENT_SET)))
}

/// `GET` path listing public rooms, of every type if `room_type` is empty.
pub fn rooms_path(room_type: &str) -> String {
    if room_type.is_empty() {
        "/matchmake/rooms".to_owned()
    } else {
        let query: String = form_urlencoded::Serializer::new(String::new())
            .append_pair("type", room_type)
            .finish();
        format!("/matchmake/rooms?{query}")
    }
}

/// The WebSocket address of a seat reservation: `base` with the reservation's
/// port, path and token. A port of `0` or an empty string leaves that part out,
/// and a reservation with neither port nor path leads to `base` itself.
/// `None` if `base` is not an absolute URL.
pub fn seat_url(base: &str, port: u16, path: &str, token: &str) -> Option<String> {
    if port == 0 && path.is_empty() {
        return Some(base.to_owned());
    }
    let mut url = Url::parse(base.trim()).ok()?;
    if !url.has_host() {
        return None;
    }
    if port != 0 {
        url.set_port(Some(port)).ok()?;
    }
    if !path.is_empty() {
        url.set_path(path);
    }
    if !token.is_empty() {
        if url.query_pairs().any(|(k, _)| k == "seatToken") {
            let existing: Vec<(String, String)> = url
                .query_pairs()
                .filter(|(k, _)| k != "seatToken")
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            let mut qp = url.query_pairs_mut();
            qp.clear();
            for (k, v) in existing {
                qp.append_pair(&k, &v);
            }
            qp.append_pair("seatToken", token);
        } else {
            url.query_pairs_mut().append_pair("seatToken", token);
        }
    }
    Some(url.into())
}

/// The room id inside a reconnection token, which is the WebSocket address the
/// seat was joined at. `None` if it is not a `ws` or `wss` URL.
pub fn reconnect_room_id(token: &str) -> Option<String> {
    let url = Url::parse(token.trim()).ok()?;
    if url.scheme() != "ws" && url.scheme() != "wss" {
        return None;
    }
    let raw = url.path().strip_prefix("/ws/").unwrap_or(url.path());
    decode_strict_utf8(raw)
}

/// Where a WebSocket URL leads.
#[cfg(any(all(not(target_arch = "wasm32"), feature = "ws"), test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WsEndpoint {
    /// `wss://`.
    pub secure: bool,
    pub host: String,
    pub port: u16,
}

/// The endpoint of a `ws://` or `wss://` URL; `None` for anything else.
#[cfg(any(all(not(target_arch = "wasm32"), feature = "ws"), test))]
pub(crate) fn ws_endpoint(url: &str) -> Option<WsEndpoint> {
    let url = Url::parse(url.trim()).ok()?;
    let secure = match url.scheme() {
        "ws" => false,
        "wss" => true,
        _ => return None,
    };
    let host = url
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    if host.is_empty() {
        return None;
    }
    Some(WsEndpoint {
        secure,
        host,
        port: url.port_or_known_default()?,
    })
}

/// Undo percent-encoding; `None` if malformed hex or invalid UTF-8.
fn decode_strict_utf8(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            out.push((high * 16 + low) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}
