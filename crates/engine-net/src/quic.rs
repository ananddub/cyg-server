//! Sans-I/O QUIC / Datagram transport powered by `quinn-proto`, `rustls`, and `rcgen`.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use quinn_proto::crypto::rustls::QuicServerConfig;
use quinn_proto::{
    Connection, ConnectionError, ConnectionHandle, DatagramEvent, Dir, Endpoint, EndpointConfig,
    Event, ReadError, ServerConfig, StreamEvent, StreamId, Transmit, VarInt,
};
use rustc_hash::FxHashMap;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::error::NetError;

#[derive(Debug)]
pub enum QuicEvent {
    Connected(ConnectionHandle),
    Lost(ConnectionHandle, ConnectionError),
    Datagram {
        handle: ConnectionHandle,
        bytes: Bytes,
    },
    StreamData {
        handle: ConnectionHandle,
        id: StreamId,
        bytes: Bytes,
    },
}

/// Generate a self-signed TLS `quinn_proto::ServerConfig` for dev/ephemeral QUIC lanes.
pub fn generate_self_signed_server_config(san: &str) -> Result<ServerConfig, NetError> {
    let cert = rcgen::generate_simple_self_signed(vec![san.to_string()])
        .map_err(|e| NetError::Quic(format!("rcgen failed: {e}")))?;
    let cert_der = CertificateDer::from(cert.cert);
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));

    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| NetError::Quic(format!("rustls versions failed: {e}")))?
    .with_no_client_auth()
    .with_single_cert(vec![cert_der], key_der)
    .map_err(|e| NetError::Quic(format!("rustls cert failed: {e}")))?;

    tls.alpn_protocols = vec![b"cyg-game".to_vec()];
    let quic_crypto = QuicServerConfig::try_from(tls)
        .map_err(|e| NetError::Quic(format!("QuicServerConfig failed: {e}")))?;
    Ok(ServerConfig::with_crypto(Arc::new(quic_crypto)))
}

/// Largest message accepted on a single QUIC stream.
pub use engine_constants::net::QUIC_MAX_STREAM_MESSAGE;

pub struct QuicEngine {
    endpoint: Endpoint,
    connections: FxHashMap<ConnectionHandle, Connection>,
    /// Streams whose message has not finished arriving.
    partial: FxHashMap<(ConnectionHandle, StreamId), BytesMut>,
    outbox: VecDeque<(SocketAddr, Bytes)>,
    tx_buf: Vec<u8>,
    /// Reused by [`QuicEngine::tick`] so a tick allocates nothing for the handle list.
    handle_scratch: Vec<ConnectionHandle>,
}

impl QuicEngine {
    pub fn server_self_signed(san: &str) -> Result<Self, NetError> {
        let server_cfg = generate_self_signed_server_config(san)?;
        let mut endpoint = EndpointConfig::default();
        // The port is shared with other protocols, told apart by their first
        // byte. Clients must keep setting the bit that marks QUIC (RFC 9287
        // otherwise lets them vary it).
        endpoint.grease_quic_bit(false);
        Ok(Self::server(endpoint, server_cfg))
    }

    pub fn server(endpoint_config: EndpointConfig, server_config: ServerConfig) -> Self {
        let server_config = Arc::new(server_config);
        Self {
            endpoint: Endpoint::new(Arc::new(endpoint_config), Some(server_config), false, None),
            connections: FxHashMap::default(),
            partial: FxHashMap::default(),
            outbox: VecDeque::new(),
            tx_buf: Vec::with_capacity(2048),
            handle_scratch: Vec::new(),
        }
    }

    pub fn handle_datagram(
        &mut self,
        remote: SocketAddr,
        data: BytesMut,
        now: Instant,
    ) -> Vec<QuicEvent> {
        let mut events = Vec::new();
        self.tx_buf.clear();

        match self.endpoint.handle(now, remote, None, None, data, &mut self.tx_buf) {
            Some(DatagramEvent::NewConnection(incoming)) => {
                self.tx_buf.clear();
                match self.endpoint.accept(incoming, now, &mut self.tx_buf, None) {
                    Ok((handle, conn)) => {
                        self.connections.insert(handle, conn);
                        // `Connected` is reported once the handshake completes.
                        self.drain_conn_events(handle, now, &mut events);
                    }
                    Err(err) => {
                        if let Some(transmit) = err.response {
                            let payload = Bytes::copy_from_slice(&self.tx_buf[..transmit.size]);
                            self.outbox.push_back((transmit.destination, payload));
                        }
                    }
                }
            }
            Some(DatagramEvent::ConnectionEvent(handle, ev)) => {
                if let Some(conn) = self.connections.get_mut(&handle) {
                    conn.handle_event(ev);
                    self.drain_conn_events(handle, now, &mut events);
                }
            }
            Some(DatagramEvent::Response(transmit)) => {
                if !self.tx_buf.is_empty() {
                    let payload = Bytes::copy_from_slice(&self.tx_buf[..transmit.size]);
                    self.outbox.push_back((transmit.destination, payload));
                }
            }
            None => {}
        }
        events
    }

    /// Drive timers (retransmission, idle timeout, close) and flush queued output.
    /// Call this regularly, including after any `send_*` call.
    pub fn tick(&mut self, now: Instant) -> Vec<QuicEvent> {
        let mut events = Vec::new();
        let mut handles = std::mem::take(&mut self.handle_scratch);
        handles.clear();
        handles.extend(self.connections.keys().copied());
        for &handle in &handles {
            if let Some(conn) = self.connections.get_mut(&handle)
                && conn.poll_timeout().is_some_and(|deadline| deadline <= now)
            {
                conn.handle_timeout(now);
            }
            self.drain_conn_events(handle, now, &mut events);
        }
        self.handle_scratch = handles;
        events
    }

    /// The round trip the connection has measured, and a ping to be acknowledged
    /// so that the figure stays current. Sent by the next [`Self::tick`].
    pub fn probe(&mut self, handle: ConnectionHandle) -> Option<Duration> {
        let connection = self.connections.get_mut(&handle)?;
        let rtt = connection.rtt();
        connection.ping();
        Some(rtt)
    }

    pub fn remote_address(&self, handle: ConnectionHandle) -> Option<SocketAddr> {
        self.connections.get(&handle).map(Connection::remote_address)
    }

    /// Close a connection; its state is released once the peer had time to hear it.
    pub fn close(&mut self, handle: ConnectionHandle, now: Instant) {
        if let Some(conn) = self.connections.get_mut(&handle) {
            conn.close(now, VarInt::from_u32(0), Bytes::new());
        }
        self.partial.retain(|(h, _), _| *h != handle);
        let mut ignored = Vec::new();
        self.drain_conn_events(handle, now, &mut ignored);
    }

    fn drain_conn_events(
        &mut self,
        handle: ConnectionHandle,
        now: Instant,
        events: &mut Vec<QuicEvent>,
    ) {
        let mut endpoint_events = Vec::new();
        if let Some(conn) = self.connections.get_mut(&handle) {
            while let Some(ev) = conn.poll() {
                match ev {
                    Event::Connected => events.push(QuicEvent::Connected(handle)),
                    Event::ConnectionLost { reason } => {
                        events.push(QuicEvent::Lost(handle, reason));
                    }
                    Event::DatagramReceived => {
                        while let Some(bytes) = conn.datagrams().recv() {
                            events.push(QuicEvent::Datagram { handle, bytes });
                        }
                    }
                    Event::Stream(StreamEvent::Opened { dir }) => {
                        while let Some(id) = conn.streams().accept(dir) {
                            read_stream(conn, &mut self.partial, handle, id, events);
                        }
                    }
                    Event::Stream(StreamEvent::Readable { id }) => {
                        read_stream(conn, &mut self.partial, handle, id, events);
                    }
                    _ => {}
                }
            }
            while let Some(ep_ev) = conn.poll_endpoint_events() {
                endpoint_events.push(ep_ev);
            }
        }
        for ep_ev in endpoint_events {
            let drained = ep_ev.is_drained();
            if let Some(conn_ev) = self.endpoint.handle_event(handle, ep_ev)
                && let Some(c) = self.connections.get_mut(&handle)
            {
                c.handle_event(conn_ev);
            }
            if drained {
                self.connections.remove(&handle);
                self.partial.retain(|(h, _), _| *h != handle);
            }
        }
        while let Some(t) = self.poll_conn_transmit(handle, now) {
            self.outbox.push_back(t);
        }
    }

    fn poll_conn_transmit(
        &mut self,
        handle: ConnectionHandle,
        now: Instant,
    ) -> Option<(SocketAddr, Bytes)> {
        let conn = self.connections.get_mut(&handle)?;
        self.tx_buf.clear();
        let Transmit {
            destination, size, ..
        } = conn.poll_transmit(now, 1, &mut self.tx_buf)?;
        Some((destination, Bytes::copy_from_slice(&self.tx_buf[..size])))
    }

    pub fn send_datagram(&mut self, handle: ConnectionHandle, data: Bytes) -> Result<(), NetError> {
        let conn = self
            .connections
            .get_mut(&handle)
            .ok_or_else(|| NetError::Quic("connection handle not found".into()))?;
        conn.datagrams()
            .send(data, true)
            .map_err(|e| NetError::Quic(format!("datagram send failed: {e:?}")))?;
        Ok(())
    }

    /// Open a reliable QUIC unidirectional stream, write `data`, and finish it.
    pub fn send_reliable_stream(
        &mut self,
        handle: ConnectionHandle,
        data: &[u8],
    ) -> Result<StreamId, NetError> {
        let conn = self
            .connections
            .get_mut(&handle)
            .ok_or_else(|| NetError::Quic("connection handle not found".into()))?;
        let id = conn
            .streams()
            .open(Dir::Uni)
            .ok_or_else(|| NetError::Quic("no uni stream slots available".into()))?;
        let mut stream = conn.send_stream(id);
        let written = stream
            .write(data)
            .map_err(|e| NetError::Quic(format!("stream write failed: {e:?}")))?;
        if written != data.len() {
            let _ = stream.reset(VarInt::from_u32(1));
            return Err(NetError::Quic("stream flow control exhausted".into()));
        }
        let _ = stream.finish();
        Ok(id)
    }

    pub fn poll_outbox(&mut self) -> Option<(SocketAddr, Bytes)> {
        self.outbox.pop_front()
    }

    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }
}

/// Append whatever a stream has delivered; emit the message once it is finished.
fn read_stream(
    conn: &mut Connection,
    partial: &mut FxHashMap<(ConnectionHandle, StreamId), BytesMut>,
    handle: ConnectionHandle,
    id: StreamId,
    events: &mut Vec<QuicEvent>,
) {
    let mut recv = conn.recv_stream(id);
    let Ok(mut chunks) = recv.read(true) else {
        return;
    };
    let acc = partial.entry((handle, id)).or_default();
    let finished = loop {
        match chunks.next(usize::MAX) {
            Ok(Some(chunk)) => {
                if acc.len() + chunk.bytes.len() > QUIC_MAX_STREAM_MESSAGE {
                    break Some(false);
                }
                acc.extend_from_slice(&chunk.bytes);
            }
            Ok(None) => break Some(true),
            Err(ReadError::Blocked) => break None,
            Err(ReadError::Reset(_)) => break Some(false),
        }
    };
    let _ = chunks.finalize();
    let Some(complete) = finished else {
        return;
    };
    let message = partial.remove(&(handle, id)).unwrap_or_default();
    if !complete {
        let _ = conn.recv_stream(id).stop(VarInt::from_u32(1));
    } else if !message.is_empty() {
        events.push(QuicEvent::StreamData {
            handle,
            id,
            bytes: message.freeze(),
        });
    }
}
