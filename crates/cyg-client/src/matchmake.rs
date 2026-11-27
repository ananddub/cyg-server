//! Matchmaking addresses: which path to request and where a seat leads. The host
//! performs the HTTP requests and reads the JSON replies.

/// `POST` path of a matchmaking call; `None` for an unknown method. `name` is a
/// room type, or a room id for `joinById`.
pub fn matchmake_path(method: &str, name: &str) -> Option<String> {
    matches!(method, "joinOrCreate" | "create" | "join" | "joinById").then(|| {
        let name = encode(name, is_component_byte);
        format!("/matchmake/{method}/{name}")
    })
}

/// `GET` path listing public rooms, of every type if `room_type` is empty.
pub fn rooms_path(room_type: &str) -> String {
    if room_type.is_empty() {
        "/matchmake/rooms".to_owned()
    } else {
        let room_type = encode(room_type, is_component_byte);
        format!("/matchmake/rooms?type={room_type}")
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
    let mut url = Url::parse(base)?;
    if port != 0 {
        url.port = Some(port);
    }
    if !path.is_empty() {
        let slash = if path.starts_with('/') { "" } else { "/" };
        url.path = format!("{slash}{}", encode(path, is_path_byte));
    }
    if !token.is_empty() {
        url.set_query("seatToken", token);
    }
    Some(url.serialize())
}

/// The room id inside a reconnection token, which is the WebSocket address the
/// seat was joined at. `None` if it is not a `ws` or `wss` URL.
pub fn reconnect_room_id(token: &str) -> Option<String> {
    let url = Url::parse(token)?;
    if url.scheme != "ws" && url.scheme != "wss" {
        return None;
    }
    decode(url.path.strip_prefix("/ws/").unwrap_or(&url.path))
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
    let url = Url::parse(url)?;
    let secure = match url.scheme.as_str() {
        "ws" => false,
        "wss" => true,
        _ => return None,
    };
    let host = url.host.trim_start_matches('[').trim_end_matches(']');
    Some(WsEndpoint {
        secure,
        host: host.to_owned(),
        port: url.port.unwrap_or(if secure { 443 } else { 80 }),
    })
}

/// Bytes `encodeURIComponent` leaves alone.
fn is_component_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b)
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_graphic() && !b"\"#<>?`{}".contains(&b)
}

fn is_form_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"*-._".contains(&b)
}

fn encode(text: &str, keep: fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if keep(b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Undo percent-encoding; `None` if it is malformed or not UTF-8.
fn decode(text: &str) -> Option<String> {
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

/// The parts of an absolute `scheme://host` URL.
struct Url {
    scheme: String,
    /// `user@` if present, else empty.
    user: String,
    host: String,
    port: Option<u16>,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

impl Url {
    fn parse(text: &str) -> Option<Self> {
        let (scheme, rest) = text.trim().split_once("://")?;
        if !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            || !scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        {
            return None;
        }
        let (rest, fragment) = match rest.split_once('#') {
            Some((rest, fragment)) => (rest, Some(fragment.to_owned())),
            None => (rest, None),
        };
        let (rest, query) = match rest.split_once('?') {
            Some((rest, query)) => (rest, Some(query.to_owned())),
            None => (rest, None),
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (user, host_port) = authority.split_at(authority.rfind('@').map_or(0, |at| at + 1));
        // A colon inside `[...]` belongs to an IPv6 address.
        let port_at = host_port
            .rfind(':')
            .filter(|&at| host_port.rfind(']').is_none_or(|end| at > end));
        let (host, port) = match port_at {
            Some(at) => (&host_port[..at], &host_port[at + 1..]),
            None => (host_port, ""),
        };
        if host.is_empty() || host.contains(char::is_whitespace) {
            return None;
        }
        let port = match port {
            "" => None,
            digits if digits.bytes().all(|b| b.is_ascii_digit()) => Some(digits.parse().ok()?),
            _ => return None,
        };
        Some(Self {
            scheme: scheme.to_ascii_lowercase(),
            user: user.to_owned(),
            host: host.to_ascii_lowercase(),
            port,
            path: if path.is_empty() { "/" } else { path }.to_owned(),
            query,
            fragment,
        })
    }

    /// Replace every `name` parameter with one holding `value`.
    fn set_query(&mut self, name: &str, value: &str) {
        let pair = format!("{name}={}", encode(value, is_form_byte).replace("%20", "+"));
        let mut parts = Vec::new();
        let mut placed = false;
        for part in self.query.as_deref().unwrap_or("").split('&') {
            if part.split('=').next() == Some(name) {
                if !placed {
                    parts.push(pair.as_str());
                    placed = true;
                }
            } else if !part.is_empty() {
                parts.push(part);
            }
        }
        if !placed {
            parts.push(pair.as_str());
        }
        self.query = Some(parts.join("&"));
    }

    fn serialize(&self) -> String {
        let mut out = format!("{}://{}{}", self.scheme, self.user, self.host);
        let default = match self.scheme.as_str() {
            "ws" | "http" => Some(80),
            "wss" | "https" => Some(443),
            _ => None,
        };
        if let Some(port) = self.port.filter(|&p| Some(p) != default) {
            out.push_str(&format!(":{port}"));
        }
        out.push_str(&self.path);
        for (mark, part) in [('?', &self.query), ('#', &self.fragment)] {
            if let Some(part) = part {
                out.push(mark);
                out.push_str(part);
            }
        }
        out
    }
}
