//! Non-blocking `mio` + `tungstenite` WebSocket listener and connection state machine.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use mio::Token;
use mio::net::{TcpListener, TcpStream};
use tungstenite::handshake::MidHandshake;
use tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response, ServerHandshake};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

use crate::error::NetError;

pub const WS_LISTENER_TOKEN: Token = Token(1);
pub const WS_PEER_TOKEN_BASE: usize = 16;

/// Largest inbound WebSocket message or frame.
pub const WS_MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Outbound bytes buffered for a slow reader before the connection is dropped.
pub const WS_MAX_WRITE_BUFFER_BYTES: usize = 1024 * 1024;

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(WS_MAX_MESSAGE_BYTES))
        .max_frame_size(Some(WS_MAX_MESSAGE_BYTES))
        .max_write_buffer_size(WS_MAX_WRITE_BUFFER_BYTES)
}

pub struct MioWsListener {
    listener: TcpListener,
    local_addr: SocketAddr,
}

impl MioWsListener {
    pub fn bind(addr: SocketAddr) -> Result<Self, NetError> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn listener_mut(&mut self) -> &mut TcpListener {
        &mut self.listener
    }

    pub fn try_accept(&self) -> std::io::Result<Option<(TcpStream, SocketAddr)>> {
        match self.listener.accept() {
            Ok((stream, addr)) => {
                let _ = stream.set_nodelay(true);
                Ok(Some((stream, addr)))
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[derive(Default, Clone)]
struct WsMetaCallback {
    meta: Arc<Mutex<(String, Option<String>)>>,
}

impl Callback for WsMetaCallback {
    fn on_request(self, req: &Request, resp: Response) -> Result<Response, ErrorResponse> {
        let uri = req.uri();
        let path = uri.path().trim_start_matches('/');
        let mut room = String::new();
        if let Some(rest) = path.strip_prefix("ws/") {
            if !rest.is_empty() {
                room = rest.to_string();
            }
        } else if !path.is_empty() {
            room = path.to_string();
        }
        let mut seat_token = None;
        if let Some(q) = uri.query() {
            for pair in q.split('&') {
                if let Some(tok) = pair.strip_prefix("seatToken=") {
                    seat_token = Some(tok.to_string());
                }
            }
        }
        if let Ok(mut guard) = self.meta.lock() {
            *guard = (room, seat_token);
        }
        Ok(resp)
    }
}

enum WsPhase {
    Handshaking(Option<MidHandshake<ServerHandshake<TcpStream, WsMetaCallback>>>),
    Ready(Box<WebSocket<TcpStream>>),
    Closed,
}

pub struct MioWsConn {
    phase: WsPhase,
    meta: Arc<Mutex<(String, Option<String>)>>,
    pending_write: bool,
}

impl MioWsConn {
    /// Begin non-blocking WebSocket handshake on a `mio::net::TcpStream`.
    pub fn accept(stream: TcpStream) -> Self {
        let cb = WsMetaCallback::default();
        let meta = Arc::clone(&cb.meta);
        match tungstenite::accept_hdr_with_config(stream, cb, Some(ws_config())) {
            Ok(ws) => Self {
                phase: WsPhase::Ready(Box::new(ws)),
                meta,
                pending_write: false,
            },
            Err(HandshakeError::Interrupted(mid)) => Self {
                phase: WsPhase::Handshaking(Some(mid)),
                meta,
                pending_write: false,
            },
            Err(HandshakeError::Failure(_)) => Self {
                phase: WsPhase::Closed,
                meta,
                pending_write: false,
            },
        }
    }

    pub fn room_and_token(&self) -> (String, Option<String>) {
        self.meta
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn stream_mut(&mut self) -> Option<&mut TcpStream> {
        match &mut self.phase {
            WsPhase::Handshaking(Some(mid)) => Some(mid.get_mut().get_mut()),
            WsPhase::Ready(ws) => Some(ws.get_mut()),
            _ => None,
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.phase, WsPhase::Ready(_))
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.phase, WsPhase::Closed)
    }

    /// Advance handshake if still pending; returns `true` when ready (or already ready).
    pub fn poll_handshake(&mut self) -> bool {
        let WsPhase::Handshaking(ref mut slot) = self.phase else {
            return matches!(self.phase, WsPhase::Ready(_));
        };
        let Some(mid) = slot.take() else {
            self.phase = WsPhase::Closed;
            return false;
        };
        match mid.handshake() {
            Ok(ws) => {
                self.phase = WsPhase::Ready(Box::new(ws));
                true
            }
            Err(HandshakeError::Interrupted(next)) => {
                *slot = Some(next);
                false
            }
            Err(HandshakeError::Failure(_)) => {
                self.phase = WsPhase::Closed;
                false
            }
        }
    }

    /// Drain all available WebSocket binary/text payloads via callback without allocating a `Vec`.
    pub fn drain_messages_with(&mut self, mut on_msg: impl FnMut(&[u8])) {
        if !self.poll_handshake() {
            return;
        }
        let WsPhase::Ready(ref mut ws) = self.phase else {
            return;
        };
        loop {
            match ws.read() {
                Ok(Message::Binary(b)) => on_msg(&b),
                Ok(Message::Text(t)) => on_msg(t.as_bytes()),
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                Ok(Message::Close(_)) | Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                    self.phase = WsPhase::Closed;
                    break;
                }
                Err(WsError::Io(ref e)) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.phase = WsPhase::Closed;
                    break;
                }
            }
        }
    }

    /// Drain all available WebSocket binary/text payloads into a `Vec`.
    pub fn drain_messages(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        self.drain_messages_with(|b| out.push(b.to_vec()));
        out
    }

    pub fn send_binary(&mut self, data: Bytes) -> bool {
        if !self.poll_handshake() {
            return false;
        }
        let WsPhase::Ready(ref mut ws) = self.phase else {
            return false;
        };
        match ws.send(Message::Binary(data)) {
            Ok(()) => {
                self.pending_write = false;
                true
            }
            Err(WsError::Io(ref e)) if e.kind() == ErrorKind::WouldBlock => {
                self.pending_write = true;
                true
            }
            Err(_) => {
                self.phase = WsPhase::Closed;
                false
            }
        }
    }

    /// `true` while buffered output is waiting for the socket to drain.
    pub fn has_pending_write(&self) -> bool {
        self.pending_write && !self.is_closed()
    }

    /// Retry buffered output.
    pub fn flush(&mut self) {
        let WsPhase::Ready(ref mut ws) = self.phase else {
            return;
        };
        match ws.flush() {
            Ok(()) => self.pending_write = false,
            Err(WsError::Io(ref e)) if e.kind() == ErrorKind::WouldBlock => {}
            Err(_) => self.phase = WsPhase::Closed,
        }
    }
}
