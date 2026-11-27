//! Non-blocking native WebSocket (`ws://`, and `wss://` with the `tls` feature)
//! client for Godot/Unity/Unreal/C++.
//!
//! Connecting and the handshake run on a short-lived thread, so no call here waits
//! for the network.

use std::collections::VecDeque;
use std::io::{Error, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Message, WebSocket};

use crate::core::ClientState;
use crate::matchmake::{WsEndpoint, ws_endpoint};

/// Longest wait for the TCP connection, and for each step of the handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Frames kept while the connection opens.
const MAX_QUEUED: usize = 256;
/// Bytes buffered for a connection that is not draining.
const MAX_WRITE_BUFFER: usize = 1 << 20;
/// Close codes reported when the server gave none, or nothing at all.
const NO_STATUS: u16 = 1005;
const ABNORMAL: u16 = 1006;

type Socket = Box<WebSocket<Stream>>;

/// The connection under the WebSocket.
enum Stream {
    Plain(TcpStream),
    #[cfg(feature = "tls")]
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Stream {
    fn socket(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            #[cfg(feature = "tls")]
            Self::Tls(stream) => &stream.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            #[cfg(feature = "tls")]
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(buf),
            #[cfg(feature = "tls")]
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            #[cfg(feature = "tls")]
            Self::Tls(stream) => stream.flush(),
        }
    }
}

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
    /// Start connecting to a `ws://` or `wss://` URL. Failures are reported by
    /// [`Self::take_close_notice`] after a [`Self::poll`].
    pub fn connect(url: &str) -> Result<Self, Error> {
        Self::connect_trusting(url, &[])
    }

    /// [`Self::connect`], also accepting servers certified by `roots` (DER), such
    /// as a private authority or a self-signed certificate.
    pub fn connect_trusting(url: &str, roots: &[Vec<u8>]) -> Result<Self, Error> {
        let endpoint = ws_endpoint(url)
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "expected a ws:// or wss:// URL"))?;
        if endpoint.secure && !cfg!(feature = "tls") {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "wss:// needs the tls feature",
            ));
        }
        let url = url.to_owned();
        let roots = roots.to_vec();
        let (sender, result) = channel();
        std::thread::Builder::new()
            .name("cyg-ws-connect".into())
            .spawn(move || {
                // Nobody listens any more if the transport was dropped.
                let _ = sender.send(open(&endpoint, &url, &roots));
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
fn open(endpoint: &WsEndpoint, url: &str, roots: &[Vec<u8>]) -> Option<Socket> {
    let stream = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .ok()?
        .find_map(|address| TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).ok())?;
    stream.set_nodelay(true).ok()?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT)).ok()?;
    let stream = if endpoint.secure {
        secure(stream, &endpoint.host, roots)?
    } else {
        Stream::Plain(stream)
    };
    let config = WebSocketConfig::default().max_write_buffer_size(MAX_WRITE_BUFFER);
    let (socket, _) = tungstenite::client::client_with_config(url, stream, Some(config)).ok()?;
    socket.get_ref().socket().set_nonblocking(true).ok()?;
    Some(Box::new(socket))
}

/// TLS to `host`, whose certificate must be issued by a public authority or by
/// one of `roots`.
#[cfg(feature = "tls")]
fn secure(socket: TcpStream, host: &str, roots: &[Vec<u8>]) -> Option<Stream> {
    use rustls::pki_types::{CertificateDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
    use std::sync::Arc;

    let mut trusted = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    for root in roots {
        trusted.add(CertificateDer::from(root.clone())).ok()?;
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(trusted)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).ok()?;
    let session = ClientConnection::new(Arc::new(config), name).ok()?;
    Some(Stream::Tls(Box::new(StreamOwned::new(session, socket))))
}

#[cfg(not(feature = "tls"))]
fn secure(_socket: TcpStream, _host: &str, _roots: &[Vec<u8>]) -> Option<Stream> {
    None
}
