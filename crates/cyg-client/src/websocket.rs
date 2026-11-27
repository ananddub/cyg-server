//! Non-blocking native WebSocket (`ws://`) client for Godot/Unity/Unreal/C++.
//!
//! Connecting and the handshake run on a short-lived thread, so no call here waits
//! for the network. TLS (`wss://`) is not supported.

use std::collections::VecDeque;
use std::io::{Error, ErrorKind};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Message, WebSocket};

use crate::core::ClientState;
use crate::matchmake::ws_endpoint;

/// Longest wait for the TCP connection, and for each step of the handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Frames kept while the connection opens.
const MAX_QUEUED: usize = 256;
/// Bytes buffered for a connection that is not draining.
const MAX_WRITE_BUFFER: usize = 1 << 20;
/// Close codes reported when the server gave none, or nothing at all.
const NO_STATUS: u16 = 1005;
const ABNORMAL: u16 = 1006;

type Socket = Box<WebSocket<TcpStream>>;

enum Link {
    Opening {
        result: Receiver<Option<Socket>>,
        queued: VecDeque<Vec<u8>>,
    },
    Open(Socket),
    Closed,
}

pub struct WsTransport {
    link: Link,
    /// Something arrived since [`Self::take_received`].
    received: bool,
    /// How the connection ended.
    close_notice: Option<u16>,
}

impl WsTransport {
    /// Start connecting to a `ws://` URL. Failures are reported by
    /// [`Self::take_close_notice`] after a [`Self::poll`].
    pub fn connect(url: &str) -> Result<Self, Error> {
        let (host, port) = ws_endpoint(url)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "expected a ws:// URL"))?;
        let url = url.to_owned();
        let (sender, result) = channel();
        std::thread::Builder::new()
            .name("cyg-ws-connect".into())
            .spawn(move || {
                // Nobody listens any more if the transport was dropped.
                let _ = sender.send(open(&host, port, &url));
            })?;
        Ok(Self {
            link: Link::Opening {
                result,
                queued: VecDeque::new(),
            },
            received: false,
            close_notice: None,
        })
    }

    /// Send one frame as a binary message; queued while the connection opens.
    pub fn send(&mut self, frame: &[u8]) -> bool {
        match &mut self.link {
            Link::Opening { queued, .. } => {
                let room = queued.len() < MAX_QUEUED;
                if room {
                    queued.push_back(frame.to_vec());
                }
                room
            }
            Link::Open(socket) => match socket.write(Message::binary(frame.to_vec())) {
                Ok(()) => {
                    self.flush();
                    true
                }
                Err(tungstenite::Error::WriteBufferFull(_)) => false,
                Err(error) if would_block(&error) => true,
                Err(_) => {
                    self.end(ABNORMAL);
                    false
                }
            },
            Link::Closed => false,
        }
    }

    /// Finish connecting, apply what arrived and send what is buffered. Returns the
    /// number of server payloads applied.
    pub fn poll(&mut self, state: &mut ClientState) -> usize {
        self.finish_opening();
        let mut applied = 0;
        while let Link::Open(socket) = &mut self.link {
            match socket.read() {
                Ok(Message::Binary(bytes)) => {
                    self.received = true;
                    state.feed_packet(&bytes);
                    applied += 1;
                }
                Ok(Message::Text(text)) => {
                    self.received = true;
                    state.feed_packet(text.as_bytes());
                    applied += 1;
                }
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {
                    self.received = true;
                }
                Ok(Message::Close(frame)) => {
                    // Send the reply before letting go of the socket.
                    let _ = socket.flush();
                    self.end(frame.map_or(NO_STATUS, |f| u16::from(f.code)));
                }
                Err(error) if would_block(&error) => break,
                Err(_) => self.end(ABNORMAL),
            }
        }
        self.flush();
        applied
    }

    /// Begin closing with `code`; keep polling until the server answers. `false` if
    /// there is no open connection to tell.
    pub fn close(&mut self, code: u16) -> bool {
        let Link::Open(socket) = &mut self.link else {
            return false;
        };
        let _ = socket.close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: Default::default(),
        }));
        self.flush();
        true
    }

    /// Whether anything arrived since the previous call.
    pub fn take_received(&mut self) -> bool {
        std::mem::take(&mut self.received)
    }

    /// The close code, once the connection has ended.
    pub fn take_close_notice(&mut self) -> Option<u16> {
        self.close_notice.take()
    }

    fn finish_opening(&mut self) {
        let Link::Opening { result, queued } = &mut self.link else {
            return;
        };
        match result.try_recv() {
            Ok(Some(socket)) => {
                let queued = std::mem::take(queued);
                self.link = Link::Open(socket);
                for frame in queued {
                    self.send(&frame);
                }
            }
            Err(TryRecvError::Empty) => {}
            Ok(None) | Err(TryRecvError::Disconnected) => self.end(ABNORMAL),
        }
    }

    fn flush(&mut self) {
        if let Link::Open(socket) = &mut self.link
            && let Err(error) = socket.flush()
            && !would_block(&error)
            // After a close, the next read reports how the connection ended.
            && !matches!(error, tungstenite::Error::ConnectionClosed)
        {
            self.end(ABNORMAL);
        }
    }

    fn end(&mut self, code: u16) {
        self.link = Link::Closed;
        self.close_notice.get_or_insert(code);
    }
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(e) if e.kind() == ErrorKind::WouldBlock)
}

/// Connect and shake hands, blocking; the socket is non-blocking afterwards.
fn open(host: &str, port: u16, url: &str) -> Option<Socket> {
    let stream = (host, port)
        .to_socket_addrs()
        .ok()?
        .find_map(|address| TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).ok())?;
    stream.set_nodelay(true).ok()?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT)).ok()?;
    let config = WebSocketConfig::default().max_write_buffer_size(MAX_WRITE_BUFFER);
    let (socket, _) = tungstenite::client::client_with_config(url, stream, Some(config)).ok()?;
    socket.get_ref().set_nonblocking(true).ok()?;
    Some(Box::new(socket))
}
