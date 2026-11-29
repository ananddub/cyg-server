//! Non-blocking `mio` + `tungstenite` WebSocket listener and connection state machine.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use rustls::ServerConfig;

use bytes::Bytes;
use mio::Token;
use mio::net::{TcpListener, TcpStream};
use tungstenite::handshake::MidHandshake;
use tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response, ServerHandshake};
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

use crate::error::NetError;
use crate::tls::ServerStream;

pub const WS_LISTENER_TOKEN: Token = Token(engine_constants::net::WS_LISTENER_TOKEN_ID);
pub use engine_constants::net::{
    WS_MAX_MESSAGE_BYTES, WS_MAX_WRITE_BUFFER_BYTES, WS_PEER_TOKEN_BASE,
};

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(WS_MAX_MESSAGE_BYTES))
        .max_frame_size(Some(WS_MAX_MESSAGE_BYTES))
        .max_write_buffer_size(WS_MAX_WRITE_BUFFER_BYTES)
}

pub struct MioWsListener {
    listener: TcpListener,
    local_addr: SocketAddr,
    tls: Option<Arc<ServerConfig>>,
}

impl MioWsListener {
    pub fn bind(addr: SocketAddr) -> Result<Self, NetError> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
            tls: None,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Serve `wss://`: every connection must speak TLS.
    pub fn with_tls(mut self, config: Arc<ServerConfig>) -> Self {
        self.tls = Some(config);
        self
    }

    pub fn listener_mut(&mut self) -> &mut TcpListener {
        &mut self.listener
    }

    pub fn try_accept(&self) -> std::io::Result<Option<(ServerStream, SocketAddr)>> {
        match self.listener.accept() {
            Ok((stream, addr)) => {
                let _ = stream.set_nodelay(true);
                let stream = match &self.tls {
                    Some(config) => ServerStream::tls(stream, config.clone())?,
                    None => ServerStream::Plain(stream),
                };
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
    Handshaking(Option<MidHandshake<ServerHandshake<ServerStream, WsMetaCallback>>>),
    Ready(Box<WebSocket<ServerStream>>),
    Closed,
}

pub struct MioWsConn {
    phase: WsPhase,
    meta: Arc<Mutex<(String, Option<String>)>>,
    pending_write: bool,
    peer_close_code: Option<u16>,
    /// A frame of any kind arrived since [`Self::take_activity`].
    activity: bool,
    /// The ping awaiting its pong, and whether that pong has arrived.
    probe: Option<u64>,
    probe_answered: bool,
}

impl MioWsConn {
    /// Begin a non-blocking WebSocket handshake on an accepted connection.
    pub fn accept(stream: ServerStream) -> Self {
        let cb = WsMetaCallback::default();
        let meta = Arc::clone(&cb.meta);
        match tungstenite::accept_hdr_with_config(stream, cb, Some(ws_config())) {
            Ok(ws) => Self {
                phase: WsPhase::Ready(Box::new(ws)),
                meta,
                pending_write: false,
                peer_close_code: None,
                activity: false,
                probe: None,
                probe_answered: false,
            },
            Err(HandshakeError::Interrupted(mid)) => Self {
                phase: WsPhase::Handshaking(Some(mid)),
                meta,
                pending_write: false,
                peer_close_code: None,
                activity: false,
                probe: None,
                probe_answered: false,
            },
            Err(HandshakeError::Failure(_)) => Self {
                phase: WsPhase::Closed,
                meta,
                pending_write: false,
                peer_close_code: None,
                activity: false,
                probe: None,
                probe_answered: false,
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
            WsPhase::Handshaking(Some(mid)) => Some(mid.get_mut().get_mut().socket_mut()),
            WsPhase::Ready(ws) => Some(ws.get_mut().socket_mut()),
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
        self.drain_messages_bytes_with(|b| on_msg(&b));
    }

    /// Drain all available WebSocket binary/text payloads as zero-copy [`Bytes`].
    pub fn drain_messages_bytes_with(&mut self, mut on_msg: impl FnMut(Bytes)) {
        if !self.poll_handshake() {
            return;
        }
        let WsPhase::Ready(ref mut ws) = self.phase else {
            return;
        };
        loop {
            let message = ws.read();
            self.activity |= message.is_ok();
            match message {
                Ok(Message::Binary(b)) => on_msg(b),
                Ok(Message::Text(t)) => on_msg(t.into()),
                Ok(Message::Pong(payload)) => {
                    // Unrequested and outdated pongs measure nothing.
                    if self.probe.is_some_and(|n| payload[..] == n.to_le_bytes()) {
                        self.probe = None;
                        self.probe_answered = true;
                    }
                }
                Ok(Message::Ping(_) | Message::Frame(_)) => {}
                Ok(Message::Close(frame)) => {
                    self.peer_close_code = frame.map(|f| u16::from(f.code));
                    // Answer the close so the client sees a clean shutdown.
                    let _ = ws.flush();
                    self.phase = WsPhase::Closed;
                    break;
                }
                Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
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

    /// Whether any frame, pings and pongs included, arrived since the last call.
    pub fn take_activity(&mut self) -> bool {
        std::mem::take(&mut self.activity)
    }

    /// Ping the client with `nonce`. Its pong proves it is still there and times
    /// the round trip; browsers answer on their own and send nothing otherwise.
    /// Replaces any earlier ping still unanswered.
    pub fn probe(&mut self, nonce: u64) {
        let WsPhase::Ready(ref mut ws) = self.phase else {
            return;
        };
        self.probe = Some(nonce);
        match ws.send(Message::Ping(Bytes::copy_from_slice(&nonce.to_le_bytes()))) {
            Ok(()) => self.pending_write = false,
            Err(WsError::Io(ref e)) if e.kind() == ErrorKind::WouldBlock => {
                self.pending_write = true;
            }
            Err(_) => self.phase = WsPhase::Closed,
        }
    }

    /// Whether a ping is still unanswered.
    pub fn is_probing(&self) -> bool {
        self.probe.is_some()
    }

    /// Whether the latest ping was answered since the last call.
    pub fn take_probe_reply(&mut self) -> bool {
        std::mem::take(&mut self.probe_answered)
    }

    /// The close code the client sent, if it closed the connection.
    pub fn peer_close_code(&self) -> Option<u16> {
        self.peer_close_code
    }

    /// Tell the client why it is being disconnected (best effort).
    pub fn close(&mut self, code: u16) {
        if let WsPhase::Ready(ref mut ws) = self.phase {
            let _ = ws.close(Some(CloseFrame {
                code: CloseCode::from(code),
                reason: Default::default(),
            }));
            let _ = ws.flush();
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
