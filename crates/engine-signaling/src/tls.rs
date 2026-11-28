//! A TLS listener for the HTTP API and signaling.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use engine_config::LimitsConfig;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::AbortHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::server::TlsStream;
use tracing::debug;

use crate::types::ClientAddr;

use engine_constants::signaling::{HANDSHAKE_TIMEOUT, MAX_HANDSHAKES};

/// Accepts TCP connections and hands axum the ones that completed a TLS handshake.
/// Handshakes run side by side, so a slow client delays nobody.
pub struct TlsListener {
    ready: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
    local: SocketAddr,
    acceptor: AbortHandle,
}

impl TlsListener {
    /// Must be called inside a Tokio runtime. `limits` also bounds the handshakes
    /// one address may have in progress.
    pub fn new(
        listener: TcpListener,
        config: Arc<ServerConfig>,
        limits: LimitsConfig,
    ) -> io::Result<Self> {
        let local = listener.local_addr()?;
        let (sender, ready) = mpsc::channel(64);
        let acceptor = tokio::spawn(accept(listener, config.into(), limits, sender)).abort_handle();
        Ok(Self {
            ready,
            local,
            acceptor,
        })
    }
}

impl Drop for TlsListener {
    fn drop(&mut self) {
        self.acceptor.abort();
    }
}

type Pending = Arc<Mutex<HashMap<IpAddr, u32>>>;

/// An address's share of the handshakes, given back when dropped.
struct Share(Pending, IpAddr);

impl Share {
    fn take(pending: &Pending, address: IpAddr, limit: u32) -> Option<Self> {
        let mut held = pending.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(address).or_default();
        if *count >= limit {
            return None;
        }
        *count += 1;
        Some(Self(pending.clone(), address))
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                held.remove(&self.1);
            }
        }
    }
}

fn counted_for_handshake(limits: &LimitsConfig, ip: IpAddr) -> Option<IpAddr> {
    limits
        .counted_address(ip)
        .filter(|_| limits.connections_per_ip > 0)
}

async fn accept(
    listener: TcpListener,
    tls: TlsAcceptor,
    limits: LimitsConfig,
    sender: mpsc::Sender<(TlsStream<TcpStream>, SocketAddr)>,
) {
    let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let pending = Pending::default();
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let (stream, address) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                // Out of file descriptors, for instance: wait rather than spin.
                debug!(%error, "accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let counted = counted_for_handshake(&limits, address.ip());
        let share = match counted {
            Some(counted) => match Share::take(&pending, counted, limits.connections_per_ip) {
                Some(share) => Some(share),
                None => continue,
            },
            None => None,
        };
        let (tls, sender) = (tls.clone(), sender.clone());
        tokio::spawn(async move {
            let handshake = tokio::time::timeout(HANDSHAKE_TIMEOUT, tls.accept(stream)).await;
            drop((slot, share));
            if let Ok(Ok(stream)) = handshake {
                let _ = sender.send((stream, address)).await;
            }
        });
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(connection) => connection,
            // The acceptor only ends with the runtime.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.local)
    }
}

impl Connected<IncomingStream<'_, TlsListener>> for ClientAddr {
    fn connect_info(stream: IncomingStream<'_, TlsListener>) -> Self {
        Self(*stream.remote_addr())
    }
}

#[cfg(test)]
mod tls_tests {
    use super::*;

    #[test]
    fn share_take_and_drop_enforces_limit_and_cleans_map() {
        let pending = Pending::default();
        let ip: IpAddr = "203.0.113.9".parse().unwrap();

        let s1 = Share::take(&pending, ip, 2).expect("first share");
        let s2 = Share::take(&pending, ip, 2).expect("second share");
        assert!(Share::take(&pending, ip, 2).is_none(), "limit 2 reached");
        assert_eq!(*pending.lock().unwrap().get(&ip).unwrap(), 2);

        drop(s1);
        assert_eq!(*pending.lock().unwrap().get(&ip).unwrap(), 1);
        // Dropping s1 frees 1 slot without removing the map entry
        let s3 = Share::take(&pending, ip, 2).expect("slot freed");
        assert!(Share::take(&pending, ip, 2).is_none());

        drop(s2);
        drop(s3);
        assert!(!pending.lock().unwrap().contains_key(&ip), "map entry cleaned at 0");
    }

    #[test]
    fn counted_for_handshake_respects_zero_and_positive_limits() {
        let public_ip: IpAddr = "203.0.113.5".parse().unwrap();
        let mut limits = LimitsConfig::default();
        limits.connections_per_ip = 0;
        assert_eq!(counted_for_handshake(&limits, public_ip), None);
        limits.connections_per_ip = 1;
        assert_eq!(counted_for_handshake(&limits, public_ip), Some(public_ip));
    }

    #[tokio::test]
    async fn tls_listener_accepts_handshake_and_drop_aborts_acceptor() {
        use tokio_rustls::TlsConnector;
        use tokio_rustls::rustls::crypto::ring::default_provider;
        use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
        use tokio_rustls::rustls::{ClientConfig, RootCertStore};

        let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert_der = CertificateDer::from(certified.cert.der().to_vec());
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            certified.signing_key.serialize_der(),
        ));

        let provider = Arc::new(default_provider());
        let server_cfg = Arc::new(
            ServerConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der.clone()], key_der)
                .unwrap(),
        );

        let mut roots = RootCertStore::empty();
        roots.add(cert_der).unwrap();
        let client_cfg = Arc::new(
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );

        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut tls_listener = TlsListener::new(tcp, server_cfg, LimitsConfig::default()).unwrap();
        let addr = tls_listener.local_addr().unwrap();

        let connector = TlsConnector::from(client_cfg);
        let client_task = tokio::spawn(async move {
            let stream = TcpStream::connect(addr).await.unwrap();
            connector
                .connect(ServerName::try_from("localhost").unwrap(), stream)
                .await
                .unwrap()
        });

        let (_server_stream, peer_addr) =
            tokio::time::timeout(Duration::from_secs(3), tls_listener.accept())
                .await
                .expect("TLS accept timed out");
        assert_eq!(peer_addr.ip(), addr.ip());
        client_task.await.unwrap();

        drop(tls_listener);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            TcpStream::connect(addr).await.is_err(),
            "dropping TlsListener must abort acceptor and close TCP listener"
        );
    }
}
