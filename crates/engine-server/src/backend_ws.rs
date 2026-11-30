//! Persistent two-way WebSocket client to the operator's backend (`v: 2`).
//!
//! Protocol summary:
//! - Upgrade carries HMAC-SHA256 headers (`X-Cyg-Server`, `X-Cyg-Timestamp`,
//!   `X-Cyg-Nonce`, `X-Cyg-Signature`) and `Sec-WebSocket-Protocol: cyg.backend.v2`.
//! - First server frame is `hello` (repeating the signature + `sid`, `inHi`, `inBsid`, `rooms`).
//! - Backend replies `helloAck` (`bsid`, `outHi`, `heartbeatMs`).
//! - Both directions send `event` frames with monotonic `seq` and cumulative `ack { hi }`.
//! - Outbox buffers unacked S->B events across reconnects and replays `seq > outHi`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use engine_bus::{BackendIn, BackendLink, BackendOut, Bus};
use engine_config::BackendWsConfig;
use engine_constants::server::BACKEND_POLL_INTERVAL as POLL_INTERVAL;
use engine_constants::wasm::MAX_BACKEND_DATA;
use futures_util::{SinkExt, StreamExt};
use hyper::Uri;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::Value;
use smol_str::SmolStr;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{Connector, WebSocketStream};
use tracing::{debug, warn};

use crate::webhook::signature;

pub const SUBPROTOCOL: &str = "cyg.backend.v2";

/// Telemetry counters for the backend WebSocket link.
#[derive(Debug, Default)]
pub struct BackendWsMetrics {
    pub out_sent: AtomicU64,
    pub out_dropped: AtomicU64,
    pub in_received: AtomicU64,
    pub in_unroutable: AtomicU64,
    pub in_no_handler: AtomicU64,
    pub in_bad_payload: AtomicU64,
}

/// Running backend WebSocket supervisor task.
pub struct BackendWs {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    pub metrics: Arc<BackendWsMetrics>,
}

/// Parsed inbound frame from the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundFrame {
    HelloAck {
        bsid: String,
        out_hi: u64,
        heartbeat_ms: Option<u64>,
    },
    Event {
        seq: u64,
        room: Option<SmolStr>,
        room_type: Option<SmolStr>,
        event: SmolStr,
        data: Vec<u8>,
    },
    Ack {
        hi: u64,
    },
    Bye {
        reason: Option<String>,
    },
    Error {
        code: Option<String>,
        message: Option<String>,
    },
}

/// Error returned by [`parse_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    TooLarge,
    InvalidUtf8,
    InvalidJson,
    UnknownType,
    MissingField,
    BadEventName,
    DataTooLarge,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFrame<'a> {
    t: &'a str,
    #[serde(default)]
    v: Option<u32>,
    #[serde(default)]
    bsid: Option<String>,
    #[serde(default)]
    out_hi: Option<u64>,
    #[serde(default)]
    heartbeat_ms: Option<u64>,
    #[serde(default)]
    seq: Option<u64>,
    #[serde(default)]
    room: Option<String>,
    #[serde(default)]
    room_type: Option<String>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    hi: Option<u64>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

pub fn is_valid_event_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// Pure inbound frame parser (hardened & fuzzable).
pub fn parse_frame(bytes: &[u8], max_frame_bytes: usize) -> Result<InboundFrame, ParseError> {
    if bytes.len() > max_frame_bytes {
        return Err(ParseError::TooLarge);
    }
    let text = core::str::from_utf8(bytes).map_err(|_| ParseError::InvalidUtf8)?;
    let raw: RawFrame<'_> = serde_json::from_str(text).map_err(|_| ParseError::InvalidJson)?;
    match raw.t {
        "helloAck" => {
            let _ = raw.v;
            let bsid = raw.bsid.ok_or(ParseError::MissingField)?;
            let out_hi = raw.out_hi.unwrap_or(0);
            Ok(InboundFrame::HelloAck {
                bsid,
                out_hi,
                heartbeat_ms: raw.heartbeat_ms,
            })
        }
        "event" => {
            let seq = raw.seq.ok_or(ParseError::MissingField)?;
            let ev = raw.event.ok_or(ParseError::MissingField)?;
            if !is_valid_event_name(&ev) {
                return Err(ParseError::BadEventName);
            }
            let data = match raw.data {
                Some(v) => serde_json::to_vec(&v).map_err(|_| ParseError::InvalidJson)?,
                None => crate::EMPTY_JSON.to_vec(),
            };
            if data.len() > MAX_BACKEND_DATA {
                return Err(ParseError::DataTooLarge);
            }
            Ok(InboundFrame::Event {
                seq,
                room: raw.room.map(SmolStr::from),
                room_type: raw.room_type.map(SmolStr::from),
                event: SmolStr::from(ev),
                data,
            })
        }
        "ack" => {
            let hi = raw.hi.ok_or(ParseError::MissingField)?;
            Ok(InboundFrame::Ack { hi })
        }
        "bye" => Ok(InboundFrame::Bye { reason: raw.reason }),
        "error" => Ok(InboundFrame::Error {
            code: raw.code,
            message: raw.message,
        }),
        _ => Err(ParseError::UnknownType),
    }
}

/// Parse and validate a `ws://` or `wss://` URL.
pub fn parse_ws_url(url: &str) -> Option<Uri> {
    let uri: Uri = url.parse().ok()?;
    let scheme_ok = matches!(uri.scheme_str(), Some("ws" | "wss"));
    (scheme_ok && uri.host().is_some()).then_some(uri)
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn random_u64(rng: &SystemRandom) -> u64 {
    let mut buf = [0u8; 8];
    let _ = rng.fill(&mut buf);
    u64::from_le_bytes(buf)
}

fn random_nonce_hex(rng: &SystemRandom) -> String {
    let mut buf = [0u8; 16];
    let _ = rng.fill(&mut buf);
    let mut out = String::with_capacity(32);
    for b in buf {
        use core::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_rustls_connector() -> Option<Connector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Some(Connector::Rustls(Arc::new(config)))
}

struct PendingOut {
    seq: u64,
    frame: String,
    enq: Instant,
    size: usize,
}

struct Outbox {
    items: VecDeque<PendingOut>,
    bytes: usize,
    next_seq: u64,
    dropped_total: u64,
    dropped_from: Option<u64>,
    dropped_to: u64,
    live_rooms: HashMap<SmolStr, (SmolStr, u64)>,
}

impl Outbox {
    fn new() -> Self {
        Self {
            items: VecDeque::new(),
            bytes: 0,
            next_seq: 1,
            dropped_total: 0,
            dropped_from: None,
            dropped_to: 0,
            live_rooms: HashMap::new(),
        }
    }

    fn expire_ttl(&mut self, ttl: Duration, metrics: &BackendWsMetrics) {
        let now = Instant::now();
        while let Some(front) = self.items.front() {
            if now.duration_since(front.enq) > ttl {
                let popped = self.items.pop_front().unwrap();
                self.bytes = self.bytes.saturating_sub(popped.size);
                self.record_drop(popped.seq, metrics);
            } else {
                break;
            }
        }
    }

    fn record_drop(&mut self, seq: u64, metrics: &BackendWsMetrics) {
        self.dropped_total += 1;
        if self.dropped_from.is_none() {
            self.dropped_from = Some(seq);
        }
        self.dropped_to = seq;
        metrics.out_dropped.fetch_add(1, Ordering::Relaxed);
    }

    fn push_event(&mut self, ev: BackendOut, cfg: &BackendWsConfig, metrics: &BackendWsMetrics) {
        if ev.event == "room.created" {
            self.live_rooms
                .insert(ev.room.clone(), (ev.room_type.clone(), ev.room_instance));
        } else if ev.event == "room.disposed" {
            self.live_rooms.remove(&ev.room);
        }

        let seq = self.next_seq;
        self.next_seq += 1;
        let data_val: Value = serde_json::from_slice(&ev.data)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&ev.data).into_owned()));
        let frame = serde_json::json!({
            "t": "event",
            "seq": seq,
            "event": ev.event.as_str(),
            "room": ev.room.as_str(),
            "roomType": ev.room_type.as_str(),
            "instance": ev.room_instance,
            "data": data_val,
        })
        .to_string();
        let size = frame.len();

        while !self.items.is_empty()
            && (self.items.len() >= cfg.outbox_cap || self.bytes + size > cfg.outbox_max_bytes)
        {
            let popped = self.items.pop_front().unwrap();
            self.bytes = self.bytes.saturating_sub(popped.size);
            self.record_drop(popped.seq, metrics);
        }

        self.bytes += size;
        self.items.push_back(PendingOut {
            seq,
            frame,
            enq: Instant::now(),
            size,
        });
    }

    /// Append a `backend.dropped` notice at the tail of the outbox (same seq stream, replayable).
    fn inject_drop_notice(&mut self) {
        let Some(from_seq) = self.dropped_from.take() else {
            return;
        };
        let count = self.dropped_total;
        let to_seq = self.dropped_to;
        self.dropped_total = 0;
        self.dropped_to = 0;
        let seq = self.next_seq;
        self.next_seq += 1;
        let frame = serde_json::json!({
            "t": "event",
            "seq": seq,
            "event": "backend.dropped",
            "data": { "count": count, "fromSeq": from_seq, "toSeq": to_seq }
        })
        .to_string();
        let size = frame.len();
        self.bytes += size;
        self.items.push_back(PendingOut {
            seq,
            frame,
            enq: Instant::now(),
            size,
        });
    }

    /// Index of the first item whose seq is greater than `sent_seq`.
    fn first_unsent(&self, sent_seq: u64) -> usize {
        self.items.partition_point(|p| p.seq <= sent_seq)
    }

    fn ack_up_to(&mut self, hi: u64) {
        while let Some(front) = self.items.front() {
            if front.seq <= hi {
                let popped = self.items.pop_front().unwrap();
                self.bytes = self.bytes.saturating_sub(popped.size);
            } else {
                break;
            }
        }
    }

    fn drain_bus(&mut self, bus: &Bus, cfg: &BackendWsConfig, metrics: &BackendWsMetrics) {
        self.expire_ttl(Duration::from_millis(cfg.outbox_ttl_ms), metrics);
        while let Ok(ev) = bus.backend_out.rx.try_recv() {
            self.push_event(ev, cfg, metrics);
        }
    }

    fn rooms_snapshot(&self) -> Vec<Value> {
        self.live_rooms
            .iter()
            .map(|(room, (kind, inst))| {
                serde_json::json!({
                    "room": room.as_str(),
                    "roomType": kind.as_str(),
                    "instance": *inst,
                })
            })
            .collect()
    }
}

struct Backoff {
    min_ms: u64,
    max_ms: u64,
    cur_ms: u64,
}

impl Backoff {
    fn new(min_ms: u64, max_ms: u64) -> Self {
        Self {
            min_ms: min_ms.max(1),
            max_ms: max_ms.max(min_ms.max(1)),
            cur_ms: min_ms.max(1),
        }
    }

    fn reset(&mut self) {
        self.cur_ms = self.min_ms;
    }

    fn next_delay(&mut self, rng: &SystemRandom) -> Duration {
        let cap = self.cur_ms.max(1);
        let jitter = random_u64(rng) % (cap + 1);
        self.cur_ms = self.cur_ms.saturating_mul(2).min(self.max_ms);
        Duration::from_millis(jitter)
    }
}

struct InboundBucket {
    tokens: f64,
    rate: f64,
    cap: f64,
    last: Instant,
}

impl InboundBucket {
    fn new(rate_per_sec: f64) -> Self {
        Self {
            tokens: rate_per_sec,
            rate: rate_per_sec,
            cap: rate_per_sec,
            last: Instant::now(),
        }
    }

    fn take(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.cap);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

enum SessionEnd {
    Lost,
    Shutdown,
}

struct LinkState {
    sid: String,
    in_bsid: Option<String>,
    in_hi: u64,
    /// Offset making bus-level inbound seqs monotonic across backend sessions (`bsid` changes).
    in_base: u64,
    last_acked_hi: u64,
}

/// Start the persistent two-way backend WebSocket task. Returns `None` when disabled or invalid URL.
pub fn spawn(cfg: &BackendWsConfig, bus: Arc<Bus>) -> Option<BackendWs> {
    if !cfg.enabled() {
        return None;
    }
    let uri = parse_ws_url(&cfg.url)?;
    let connector = build_rustls_connector()?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, cfg.secret.as_bytes());
    let mut cfg = cfg.clone();
    cfg.clamp();
    let metrics = Arc::new(BackendWsMetrics::default());
    let metrics_clone = metrics.clone();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(run(cfg, uri, key, connector, bus, metrics_clone, stopped));
    Some(BackendWs {
        stop,
        task,
        metrics,
    })
}

impl BackendWs {
    /// Flush pending outbound events, wait up to `grace` for final acks, send `bye`, and close.
    pub async fn finish(self, grace: Duration) {
        let _ = self.stop.send(());
        if tokio::time::timeout(grace, self.task).await.is_err() {
            warn!("backend_ws still pending at shutdown");
        }
    }
}

async fn run(
    cfg: BackendWsConfig,
    uri: Uri,
    key: hmac::Key,
    connector: Connector,
    bus: Arc<Bus>,
    metrics: Arc<BackendWsMetrics>,
    mut stopped: oneshot::Receiver<()>,
) {
    let rng = SystemRandom::new();
    let sid = format!("{:016x}", random_u64(&rng));
    let mut outbox = Outbox::new();
    let mut link = LinkState {
        sid,
        in_bsid: None,
        in_hi: 0,
        in_base: 0,
        last_acked_hi: 0,
    };
    let mut backoff = Backoff::new(cfg.reconnect_min_ms, cfg.reconnect_max_ms);

    loop {
        outbox.drain_bus(&bus, &cfg, &metrics);

        let connect_timeout = Duration::from_millis(cfg.connect_timeout_ms);
        let conn = tokio::time::timeout(
            connect_timeout,
            connect_and_hello(&cfg, &uri, &key, &connector, &rng, &outbox, &mut link),
        )
        .await;

        match conn {
            Ok(Ok((ws, out_hi, hb_ms))) => {
                let established = Instant::now();
                outbox.ack_up_to(out_hi);
                bus.backend_link
                    .store(BackendLink::Up as u8, Ordering::Relaxed);
                let end = session(
                    ws,
                    &cfg,
                    &bus,
                    &metrics,
                    &mut outbox,
                    &mut link,
                    hb_ms,
                    &mut stopped,
                )
                .await;
                bus.backend_link
                    .store(BackendLink::Down as u8, Ordering::Relaxed);
                if established.elapsed() >= Duration::from_secs(1) {
                    backoff.reset();
                }
                if matches!(end, SessionEnd::Shutdown) {
                    break;
                }
            }
            Ok(Err(e)) => {
                debug!(?e, "backend_ws connect failed");
            }
            Err(_) => {
                debug!("backend_ws connect timed out");
            }
        }

        let delay = backoff.next_delay(&rng);
        let sleep_until = tokio::time::Instant::now() + delay;
        loop {
            outbox.drain_bus(&bus, &cfg, &metrics);
            tokio::select! {
                _ = &mut stopped => return,
                _ = tokio::time::sleep_until(sleep_until) => break,
                _ = tokio::time::sleep(POLL_INTERVAL) => {}
            }
        }
    }
}

type WsStream = WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_and_hello(
    cfg: &BackendWsConfig,
    uri: &Uri,
    key: &hmac::Key,
    connector: &Connector,
    rng: &SystemRandom,
    outbox: &Outbox,
    link: &mut LinkState,
) -> Result<(WsStream, u64, u64), String> {
    let ts = unix_secs();
    let nonce = random_nonce_hex(rng);
    let path = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let sig_payload = format!("{nonce}.{}.GET {path}", cfg.server_id);
    let sig = signature(key, ts, &sig_payload);

    let mut req = cfg
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("bad ws url: {e}"))?;
    let headers = req.headers_mut();
    headers.insert(
        "X-Cyg-Server",
        cfg.server_id
            .parse()
            .map_err(|_| "invalid server_id header".to_string())?,
    );
    headers.insert(
        "X-Cyg-Timestamp",
        ts.to_string()
            .parse()
            .map_err(|_| "invalid ts header".to_string())?,
    );
    headers.insert(
        "X-Cyg-Nonce",
        nonce
            .parse()
            .map_err(|_| "invalid nonce header".to_string())?,
    );
    headers.insert(
        "X-Cyg-Signature",
        sig.parse().map_err(|_| "invalid sig header".to_string())?,
    );
    headers.insert(
        "Sec-WebSocket-Protocol",
        SUBPROTOCOL
            .parse()
            .map_err(|_| "invalid subprotocol".to_string())?,
    );

    let (mut ws, _resp) =
        tokio_tungstenite::connect_async_tls_with_config(req, None, false, Some(connector.clone()))
            .await
            .map_err(|e| format!("ws handshake: {e}"))?;

    let hello = serde_json::json!({
        "t": "hello",
        "v": 2,
        "serverId": cfg.server_id,
        "sid": link.sid,
        "ts": ts,
        "nonce": nonce,
        "sig": sig,
        "inHi": link.in_hi,
        "inBsid": link.in_bsid,
        "rooms": outbox.rooms_snapshot(),
    })
    .to_string();
    ws.send(Message::Text(hello.into()))
        .await
        .map_err(|e| format!("send hello: {e}"))?;

    loop {
        match ws.next().await {
            Some(Ok(Message::Text(txt))) => {
                match parse_frame(txt.as_bytes(), cfg.max_frame_bytes) {
                    Ok(InboundFrame::HelloAck {
                        bsid,
                        out_hi,
                        heartbeat_ms,
                    }) => {
                        if link.in_bsid.as_deref() != Some(&bsid) {
                            link.in_bsid = Some(bsid);
                            link.in_base += link.in_hi;
                            link.in_hi = 0;
                            link.last_acked_hi = 0;
                        }
                        let hb = heartbeat_ms.unwrap_or(cfg.heartbeat_ms).clamp(1_000, 120_000);
                        return Ok((ws, out_hi, hb));
                    }
                    Ok(_) => return Err("expected helloAck".into()),
                    Err(e) => return Err(format!("bad helloAck: {e:?}")),
                }
            }
            Some(Ok(Message::Ping(p))) => {
                let _ = ws.send(Message::Pong(p)).await;
            }
            Some(Ok(Message::Close(_))) | None => return Err("closed before helloAck".into()),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(format!("read helloAck: {e}")),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn session(
    ws: WsStream,
    cfg: &BackendWsConfig,
    bus: &Bus,
    metrics: &BackendWsMetrics,
    outbox: &mut Outbox,
    link: &mut LinkState,
    hb_ms: u64,
    stopped: &mut oneshot::Receiver<()>,
) -> SessionEnd {
    let (mut tx, mut rx) = ws.split();

    // Replay unacked outbox items in order (drop notice, if any, goes at the tail with a fresh seq).
    outbox.inject_drop_notice();
    let mut sent_seq = 0u64;
    for i in 0..outbox.items.len() {
        let frame = outbox.items[i].frame.clone();
        let seq = outbox.items[i].seq;
        if tx.feed(Message::Text(frame.into())).await.is_err() {
            return SessionEnd::Lost;
        }
        metrics.out_sent.fetch_add(1, Ordering::Relaxed);
        sent_seq = seq;
    }
    if !outbox.items.is_empty() && tx.flush().await.is_err() {
        return SessionEnd::Lost;
    }

    let mut last_seen = Instant::now();
    let mut last_ack_sent = Instant::now();
    let mut last_ack_progress = Instant::now();
    let mut bucket = InboundBucket::new(2000.0);

    let mut hb_tick = tokio::time::interval(Duration::from_millis(hb_ms));
    hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut poll_tick = tokio::time::interval(POLL_INTERVAL);
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let hb_timeout = Duration::from_millis(cfg.heartbeat_timeout_ms);
    let ack_timeout = Duration::from_millis(cfg.ack_timeout_ms);
    let ack_delay = Duration::from_millis(cfg.ack_delay_ms);

    loop {
        tokio::select! {
            biased;
            _ = &mut *stopped => {
                outbox.drain_bus(bus, cfg, metrics);
                outbox.inject_drop_notice();
                let mut idx = outbox.first_unsent(sent_seq);
                while idx < outbox.items.len() {
                    let frame = outbox.items[idx].frame.clone();
                    if tx.feed(Message::Text(frame.into())).await.is_err() {
                        break;
                    }
                    idx += 1;
                }
                let _ = tx.flush().await;

                // Wait briefly for remaining outbox acks.
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while !outbox.items.is_empty() {
                    tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => break,
                        msg = rx.next() => match msg {
                            Some(Ok(Message::Text(txt))) => {
                                if let Ok(InboundFrame::Ack { hi }) = parse_frame(txt.as_bytes(), cfg.max_frame_bytes) {
                                    outbox.ack_up_to(hi);
                                }
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
                let bye = serde_json::json!({"t": "bye", "reason": "shutdown"}).to_string();
                let _ = tx.send(Message::Text(bye.into())).await;
                let _ = tx.send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "shutdown".into(),
                }))).await;
                return SessionEnd::Shutdown;
            }
            frame = rx.next() => {
                match frame {
                    Some(Ok(Message::Text(txt))) => {
                        last_seen = Instant::now();
                        match parse_frame(txt.as_bytes(), cfg.max_frame_bytes) {
                            Ok(InboundFrame::Event { seq, room, room_type, event, data }) => {
                                if !bucket.take() {
                                    let _ = tx.send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Again,
                                        reason: "rate limited".into(),
                                    }))).await;
                                    return SessionEnd::Lost;
                                }
                                if seq <= link.in_hi {
                                    // Duplicate; re-ack current progress.
                                    let done_hi = bus.backend_in_done.load(Ordering::Acquire).saturating_sub(link.in_base).min(link.in_hi);
                                    if done_hi > 0 {
                                        let ack = serde_json::json!({"t":"ack","hi":done_hi}).to_string();
                                        if tx.send(Message::Text(ack.into())).await.is_err() {
                                            return SessionEnd::Lost;
                                        }
                                        link.last_acked_hi = done_hi;
                                        last_ack_sent = Instant::now();
                                    }
                                } else if seq == link.in_hi + 1 {
                                    let msg = BackendIn { seq: link.in_base + seq, room, room_type, event, data };
                                    if bus.backend_in.tx.try_send(msg).is_err() {
                                        let _ = tx.send(Message::Close(Some(CloseFrame {
                                            code: CloseCode::Again,
                                            reason: "try again later".into(),
                                        }))).await;
                                        return SessionEnd::Lost;
                                    }
                                    link.in_hi = seq;
                                    metrics.in_received.fetch_add(1, Ordering::Relaxed);
                                } else {
                                    let _ = tx.send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Library(4001),
                                        reason: "sequence gap".into(),
                                    }))).await;
                                    return SessionEnd::Lost;
                                }
                            }
                            Ok(InboundFrame::Ack { hi }) => {
                                let before = outbox.items.len();
                                outbox.ack_up_to(hi);
                                let popped = before - outbox.items.len();
                                if popped > 0 || outbox.items.is_empty() {
                                    last_ack_progress = Instant::now();
                                }
                            }
                            Ok(InboundFrame::Bye { .. }) => {
                                return SessionEnd::Lost;
                            }
                            Ok(InboundFrame::Error { code, message }) => {
                                debug!(?code, ?message, "backend_ws error frame");
                            }
                            Ok(InboundFrame::HelloAck { .. }) => {}
                            Err(ParseError::TooLarge) => {
                                let _ = tx.send(Message::Close(Some(CloseFrame {
                                    code: CloseCode::Size,
                                    reason: "frame too large".into(),
                                }))).await;
                                return SessionEnd::Lost;
                            }
                            Err(e) => {
                                debug!(?e, "backend_ws invalid inbound frame");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        last_seen = Instant::now();
                        if tx.send(Message::Pong(p)).await.is_err() {
                            return SessionEnd::Lost;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_seen = Instant::now();
                    }
                    Some(Ok(Message::Binary(_))) => {
                        last_seen = Instant::now();
                    }
                    Some(Ok(Message::Frame(_))) => {
                        last_seen = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        return SessionEnd::Lost;
                    }
                }
            }
            _ = hb_tick.tick() => {
                if last_seen.elapsed() > hb_timeout {
                    return SessionEnd::Lost;
                }
                if tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return SessionEnd::Lost;
                }
            }
            _ = poll_tick.tick() => {
                outbox.drain_bus(bus, cfg, metrics);
                if outbox.items.is_empty() {
                    last_ack_progress = Instant::now();
                }
                outbox.inject_drop_notice();

                let mut flushed_needed = false;
                let mut idx = outbox.first_unsent(sent_seq);
                while idx < outbox.items.len() {
                    let frame = outbox.items[idx].frame.clone();
                    let seq = outbox.items[idx].seq;
                    if tx.feed(Message::Text(frame.into())).await.is_err() {
                        return SessionEnd::Lost;
                    }
                    metrics.out_sent.fetch_add(1, Ordering::Relaxed);
                    sent_seq = seq;
                    idx += 1;
                    flushed_needed = true;
                }

                let done_hi = bus.backend_in_done.load(Ordering::Acquire).saturating_sub(link.in_base).min(link.in_hi);
                if done_hi > link.last_acked_hi {
                    let delta = (done_hi - link.last_acked_hi) as usize;
                    if delta >= cfg.ack_every
                        || last_ack_sent.elapsed() >= ack_delay
                        || !flushed_needed
                    {
                        let ack = serde_json::json!({"t":"ack","hi":done_hi}).to_string();
                        if tx.feed(Message::Text(ack.into())).await.is_err() {
                            return SessionEnd::Lost;
                        }
                        link.last_acked_hi = done_hi;
                        last_ack_sent = Instant::now();
                        flushed_needed = true;
                    }
                }

                if flushed_needed && tx.flush().await.is_err() {
                    return SessionEnd::Lost;
                }

                if !outbox.items.is_empty() && last_ack_progress.elapsed() > ack_timeout {
                    let _ = tx.send(Message::Close(Some(CloseFrame {
                        code: CloseCode::Library(4000),
                        reason: "ack timeout".into(),
                    }))).await;
                    return SessionEnd::Lost;
                }
            }
        }
    }
}
