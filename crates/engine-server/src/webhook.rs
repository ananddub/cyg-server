//! Delivers room requests to the operator's backend (the "database hook") without
//! ever blocking the simulation thread.
//!
//! Each request is a `POST` of
//! `{"event", "room", "roomType", "requestId", "data"}` signed with
//! `X-Cyg-Signature: sha256=<hex HMAC-SHA256(secret, "<X-Cyg-Timestamp>.<body>")>`.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine_bus::{Bus, WebhookReply, WebhookRequest};
use engine_config::WebhookConfig;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::{Request, Uri, header};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use ring::hmac;
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{debug, warn};

/// Largest response body handed back to a room.
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(5);

type HttpClient = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

struct Target {
    client: HttpClient,
    url: Uri,
    key: hmac::Key,
    timeout: Duration,
}

/// Running dispatcher task.
pub struct Webhooks {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Parse and check the configured endpoint.
pub fn parse_url(url: &str) -> Option<Uri> {
    let uri: Uri = url.parse().ok()?;
    let scheme_ok = matches!(uri.scheme_str(), Some("http" | "https"));
    (scheme_ok && uri.host().is_some()).then_some(uri)
}

/// Sign `"<timestamp>.<body>"`.
pub fn signature(key: &hmac::Key, timestamp: u64, body: &str) -> String {
    let tag = hmac::sign(key, format!("{timestamp}.{body}").as_bytes());
    let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

/// Start delivering the requests rooms put on the bus. `None` when not configured.
pub fn spawn(config: &WebhookConfig, bus: Arc<Bus>) -> Option<Webhooks> {
    let url = parse_url(&config.url)?;
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_webpki_roots(rustls::crypto::ring::default_provider())
        .ok()?
        .https_or_http()
        .enable_http1()
        .build();
    let target = Arc::new(Target {
        client: Client::builder(TokioExecutor::new()).build(connector),
        url,
        key: hmac::Key::new(hmac::HMAC_SHA256, config.secret.as_bytes()),
        timeout: Duration::from_millis(config.timeout_ms),
    });
    let permits = Arc::new(Semaphore::new(config.max_in_flight));
    let (stop, mut stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut running = JoinSet::new();
        let mut draining = false;
        loop {
            while let Ok(request) = bus.webhooks.rx.try_recv() {
                let Ok(permit) = permits.clone().acquire_owned().await else {
                    return;
                };
                let (target, bus) = (target.clone(), bus.clone());
                running.spawn(async move {
                    let reply = deliver(&target, request).await;
                    let _ = bus.webhook_replies.tx.try_send(reply);
                    drop(permit);
                });
            }
            while running.try_join_next().is_some() {}
            if draining {
                break;
            }
            tokio::select! {
                _ = &mut stopped => draining = true,
                _ = tokio::time::sleep(POLL_INTERVAL) => {}
            }
        }
        while running.join_next().await.is_some() {}
    });
    Some(Webhooks { stop, task })
}

impl Webhooks {
    /// Send what is still queued (for example from `onDispose`), waiting at most
    /// `grace`. Call after the simulation has stopped.
    pub async fn finish(self, grace: Duration) {
        let _ = self.stop.send(());
        if tokio::time::timeout(grace, self.task).await.is_err() {
            warn!("webhook requests still pending at shutdown");
        }
    }
}

async fn deliver(target: &Target, request: WebhookRequest) -> WebhookReply {
    let data = serde_json::from_str::<serde_json::Value>(&request.data)
        .unwrap_or_else(|_| serde_json::Value::String(request.data.clone()));
    let body = serde_json::json!({
        "event": request.event.as_str(),
        "room": request.room.as_str(),
        "roomType": request.room_type.as_str(),
        "requestId": request.request_id,
        "data": data,
    })
    .to_string();
    let (status, response) = match tokio::time::timeout(target.timeout, post(target, body)).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(err)) => {
            debug!(event = %request.event, %err, "webhook failed");
            (0, Vec::new())
        }
        Err(_) => {
            debug!(event = %request.event, "webhook timed out");
            (0, Vec::new())
        }
    };
    WebhookReply {
        room: request.room,
        room_instance: request.room_instance,
        request_id: request.request_id,
        status,
        body: response,
    }
}

async fn post(
    target: &Target,
    body: String,
) -> Result<(u16, Vec<u8>), Box<dyn std::error::Error + Send + Sync>> {
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let request = Request::post(target.url.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-cyg-timestamp", timestamp)
        .header("x-cyg-signature", signature(&target.key, timestamp, &body))
        .body(Full::new(Bytes::from(body)))?;
    let response = target.client.request(request).await?;
    let status = response.status().as_u16();
    let bytes = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
        .collect()
        .await?
        .to_bytes();
    Ok((status, bytes.to_vec()))
}
