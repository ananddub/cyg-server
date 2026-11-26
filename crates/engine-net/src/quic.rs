//! Sans-I/O QUIC / Datagram transport powered by `quinn-proto`, `rustls`, and `rcgen`.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use bytes::{Bytes, BytesMut};
use quinn_proto::crypto::rustls::QuicServerConfig;
use quinn_proto::{
    Connection, ConnectionError, ConnectionHandle, DatagramEvent, Dir, Endpoint, EndpointConfig,
    Event, ServerConfig, StreamEvent, StreamId, Transmit,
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

pub struct QuicEngine {
    endpoint: Endpoint,
    connections: FxHashMap<ConnectionHandle, Connection>,
    outbox: VecDeque<(SocketAddr, Bytes)>,
    tx_buf: Vec<u8>,
}

impl QuicEngine {
    pub fn server_self_signed(san: &str) -> Result<Self, NetError> {
        let server_cfg = generate_self_signed_server_config(san)?;
        Ok(Self::server(EndpointConfig::default(), server_cfg))
    }

    pub fn server(endpoint_config: EndpointConfig, server_config: ServerConfig) -> Self {
        let server_config = Arc::new(server_config);
        Self {
            endpoint: Endpoint::new(Arc::new(endpoint_config), Some(server_config), false, None),
            connections: FxHashMap::default(),
            outbox: VecDeque::new(),
            tx_buf: Vec::with_capacity(2048),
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
                let mut buf = Vec::new();
                if let Ok((handle, conn)) = self.endpoint.accept(incoming, now, &mut buf, None) {
                    self.connections.insert(handle, conn);
                    events.push(QuicEvent::Connected(handle));
                }
                if !buf.is_empty() {
                    self.outbox.push_back((remote, Bytes::from(buf)));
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
                    Event::Stream(StreamEvent::Readable { id }) => {
                        let mut acc = BytesMut::new();
                        if let Ok(mut stream) = conn.recv_stream(id).read(true) {
                            while let Ok(Some(chunk)) = stream.next(usize::MAX) {
                                acc.extend_from_slice(&chunk.bytes);
                            }
                            let _ = stream.finalize();
                        }
                        if !acc.is_empty() {
                            events.push(QuicEvent::StreamData {
                                handle,
                                id,
                                bytes: acc.freeze(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            while let Some(ep_ev) = conn.poll_endpoint_events() {
                endpoint_events.push(ep_ev);
            }
            while let Some(t) = self.poll_conn_transmit(handle, now) {
                self.outbox.push_back(t);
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
            }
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
        let _ = stream
            .write(data)
            .map_err(|e| NetError::Quic(format!("stream write failed: {e:?}")))?;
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
