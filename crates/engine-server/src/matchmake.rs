//! Colyseus-style HTTP `/matchmake` router (`joinOrCreate`, `create`, `join`, `rooms`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine_bus::clock::mono_ns;
use engine_config::{AuthConfig, LimitsConfig, RoomVariantDef};
use engine_manager::{
    RoomEvent, RoomMeta, RoomRegistry, RoomSummary, TickTelemetry, is_valid_room_name,
    random_room_id,
};
use engine_signaling::ClientAddr;
use engine_webrtc_protocol::secure::UdpSecret;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::broadcast;

use crate::auth::verify_hs256;

use engine_constants::server::{
    DEFAULT_CREATE_BURST, DEFAULT_CREATE_RPS, DEFAULT_SEAT_TTL_MS,
    LOBBY_HISTORY_SIZE as LOBBY_HISTORY, MAX_JOIN_OPTIONS_BYTES as MAX_OPTIONS_BYTES,
    MAX_TRACKED_ADDRESSES,
};

#[derive(Default)]
struct LobbyLog {
    last_seq: u64,
    events: VecDeque<(u64, RoomEvent)>,
}

/// Token bucket, limiting room creation and each address's requests.
struct CreateLimiter {
    tokens: f64,
    rate: f64,
    burst: f64,
    refilled: Instant,
}

impl CreateLimiter {
    fn new(rps: u32, burst: u32) -> Self {
        Self {
            tokens: f64::from(burst),
            rate: f64::from(rps),
            burst: f64::from(burst),
            refilled: Instant::now(),
        }
    }

    fn refill(&mut self) {
        let now = Instant::now();
        let gained = now.duration_since(self.refilled).as_secs_f64() * self.rate;
        self.tokens = (self.tokens + gained).min(self.burst);
        self.refilled = now;
    }

    fn try_take(&mut self) -> bool {
        self.refill();
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

/// The request rate of each address.
#[derive(Default)]
struct AddressLimiter {
    limits: LimitsConfig,
    buckets: Mutex<HashMap<IpAddr, CreateLimiter>>,
}

impl AddressLimiter {
    fn allows(&self, address: IpAddr) -> bool {
        let rate = self.limits.matchmake_per_ip_per_second;
        let Some(address) = self.limits.counted_address(address).filter(|_| rate > 0) else {
            return true;
        };
        let mut buckets = self.buckets.lock();
        if buckets.len() >= MAX_TRACKED_ADDRESSES && !buckets.contains_key(&address) {
            // A full bucket remembers nothing worth keeping.
            buckets.retain(|_, bucket| {
                bucket.refill();
                bucket.tokens < bucket.burst
            });
            if buckets.len() >= MAX_TRACKED_ADDRESSES {
                return false;
            }
        }
        let burst = self.limits.matchmake_burst_per_ip.max(1);
        buckets
            .entry(address)
            .or_insert_with(|| CreateLimiter::new(rate, burst))
            .try_take()
    }
}

#[derive(Clone)]
pub struct MatchmakeState {
    pub rooms: Arc<RoomRegistry>,
    pub default_max_clients: u32,
    pub ws_port: u16,
    /// `0` if the server did not say.
    pub udp_port: u16,
    udp_secret: Option<UdpSecret>,
    /// Where the browser fetches the prediction module (`predictWasm` in the seat reservation).
    predict_wasm: Option<Arc<str>>,
    lobby_tx: broadcast::Sender<(u64, RoomEvent)>,
    lobby_log: Arc<Mutex<LobbyLog>>,
    create_limit: Arc<Mutex<CreateLimiter>>,
    address_limit: Arc<AddressLimiter>,
    telemetry: Option<Arc<TickTelemetry>>,
    room_types: Arc<BTreeMap<String, RoomVariantDef>>,
    auth: Arc<AuthConfig>,
    cors_origins: Arc<Vec<String>>,
    /// Serialises "find a room or create one" so concurrent joins share rooms.
    matching: Arc<Mutex<()>>,
}

impl MatchmakeState {
    pub fn new(rooms: Arc<RoomRegistry>, default_max_clients: u32, ws_port: u16) -> Self {
        let (lobby_tx, _) = broadcast::channel(256);
        let lobby_log = Arc::new(Mutex::new(LobbyLog::default()));
        let tx = lobby_tx.clone();
        let log = Arc::clone(&lobby_log);
        // Rooms currently visible in the lobby; hidden ones produce no events.
        let listed: Mutex<HashSet<String>> = Mutex::default();
        rooms.on_event(Arc::new(move |ev| {
            let Some(ev) = public_event(ev, &listed) else {
                return;
            };
            let mut log = log.lock();
            log.last_seq += 1;
            let seq = log.last_seq;
            if log.events.len() >= LOBBY_HISTORY {
                log.events.pop_front();
            }
            log.events.push_back((seq, ev.clone()));
            let _ = tx.send((seq, ev));
        }));
        Self {
            rooms,
            default_max_clients,
            ws_port,
            udp_port: 0,
            udp_secret: None,
            lobby_tx,
            lobby_log,
            create_limit: Arc::new(Mutex::new(CreateLimiter::new(
                DEFAULT_CREATE_RPS,
                DEFAULT_CREATE_BURST,
            ))),
            address_limit: Arc::default(),
            predict_wasm: None,
            telemetry: None,
            room_types: Arc::default(),
            auth: Arc::default(),
            cors_origins: Arc::new(vec!["*".to_string()]),
            matching: Arc::default(),
        }
    }

    /// Per-type settings (`[rooms.<type>]`): capacity, filters, order, defaults.
    pub fn with_room_types(mut self, types: BTreeMap<String, RoomVariantDef>) -> Self {
        self.room_types = Arc::new(types);
        self
    }

    /// URL of the prediction module, handed to every client in its seat reservation.
    pub fn with_predict_wasm(mut self, url: Option<String>) -> Self {
        self.predict_wasm = url.map(Arc::from);
        self
    }

    pub fn with_auth(mut self, auth: AuthConfig) -> Self {
        self.auth = Arc::new(auth);
        self
    }

    /// Browser origins allowed to call the API (`"*"` allows any).
    pub fn with_cors_origins(mut self, origins: Vec<String>) -> Self {
        self.cors_origins = Arc::new(origins);
        self
    }

    /// Limit room creation to `rps` per second with bursts of `burst`.
    pub fn with_create_limit(mut self, rps: u32, burst: u32) -> Self {
        self.create_limit = Arc::new(Mutex::new(CreateLimiter::new(rps, burst)));
        self
    }

    /// Limit each address's matchmaking requests. Addresses are known only if the
    /// router is served with `into_make_service_with_connect_info::<ClientAddr>`.
    pub fn with_address_limits(mut self, limits: LimitsConfig) -> Self {
        self.address_limit = Arc::new(AddressLimiter {
            limits,
            buckets: Mutex::default(),
        });
        self
    }

    /// Tell native clients which UDP port their seat is on.
    pub fn with_udp_port(mut self, udp_port: u16) -> Self {
        self.udp_port = udp_port;
        self
    }

    /// Give each seat a credential for encrypted UDP.
    pub fn with_udp_secret(mut self, secret: UdpSecret) -> Self {
        self.udp_secret = Some(secret);
        self
    }

    /// Export simulation tick latency through `/metrics`.
    pub fn with_telemetry(mut self, telemetry: Arc<TickTelemetry>) -> Self {
        self.telemetry = Some(telemetry);
        self
    }

    fn may_create(&self) -> bool {
        self.create_limit
            .lock()
            .try_take()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeatReservation {
    /// Room instance id (same as `room_id`).
    room: String,
    room_id: String,
    room_type: String,
    ws_port: u16,
    udp_port: u16,
    ws_path: String,
    reserved: bool,
    seat_token: String,
    /// For encrypted UDP; only worth anything if it travelled over HTTPS.
    #[serde(skip_serializing_if = "Option::is_none")]
    udp_credential: Option<String>,
    /// URL of the prediction wasm, when the server was configured with one (`predict_wasm_url`).
    #[serde(skip_serializing_if = "Option::is_none")]
    predict_wasm: Option<String>,
    expires_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsumeResponse {
    room: String,
    ws_port: u16,
    udp_port: u16,
    ok: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LobbyEventPayload {
    seq: u64,
    kind: &'static str,
    room: Option<RoomListing>,
    room_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RoomListing {
    id: String,
    /// Room type.
    variant: String,
    clients: u32,
    max_clients: u32,
    locked: bool,
    metadata: Option<Value>,
}

impl RoomListing {
    pub(crate) fn from_summary(s: &RoomSummary) -> Self {
        let kind = if s.variant == "default" {
            &s.id
        } else {
            &s.variant
        };
        Self {
            id: s.id.to_string(),
            variant: kind.to_string(),
            clients: s.connected,
            max_clients: s.max_clients,
            locked: s.locked,
            metadata: s.listing.metadata.as_deref().map(|text| {
                serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()))
            }),
        }
    }
}

/// Translate a registry event into what the public lobby may learn.
pub(crate) fn public_event(
    ev: RoomEvent,
    listed: &Mutex<HashSet<String>>,
) -> Option<RoomEvent> {
    let mut listed = listed.lock();
    match &ev {
        RoomEvent::Created(s) | RoomEvent::Updated(s) => {
            if s.is_listed() {
                listed.insert(s.id.to_string());
                Some(ev)
            } else {
                listed
                    .remove(s.id.as_str())
                    .then(|| RoomEvent::Removed(s.id.clone()))
            }
        }
        RoomEvent::Removed(id) => listed.remove(id.as_str()).then_some(ev),
    }
}

type Refusal = (StatusCode, String);

fn refuse(status: StatusCode, why: impl ToString) -> Refusal {
    (status, why.to_string())
}

fn parse_options(body: &[u8]) -> Result<Map<String, Value>, Refusal> {
    if body.is_empty() {
        return Ok(Map::new());
    }
    if body.len() > MAX_OPTIONS_BYTES {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "options too large"));
    }
    match serde_json::from_slice(body) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(refuse(
            StatusCode::BAD_REQUEST,
            "options must be a JSON object",
        )),
    }
}

/// The verified claims of the request, or `None` for an anonymous one.
fn authenticate(auth: &AuthConfig, headers: &HeaderMap) -> Result<Option<Value>, Refusal> {
    if auth.jwt_secret.is_empty() {
        return Ok(None);
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let Some(token) = token else {
        if auth.required {
            return Err(refuse(StatusCode::UNAUTHORIZED, "authentication required"));
        }
        return Ok(None);
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    verify_hs256(token, auth.jwt_secret.as_bytes(), now)
        .map(|claims| Some(Value::Object(claims)))
        .map_err(|err| refuse(StatusCode::UNAUTHORIZED, err))
}

/// Values of the `filter_by` keys present in `options`.
fn filter_values(def: Option<&RoomVariantDef>, options: &Map<String, Value>) -> Vec<(String, String)> {
    def.map(|d| d.filter_by.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|key| Some((key.clone(), options.get(key)?.to_string())))
        .collect()
}

fn sort_rooms(rooms: &mut [RoomMeta], order: &[String]) {
    let metadata_value = |room: &RoomMeta, key: &str| -> Option<Value> {
        let text = room.listing.metadata.as_deref()?;
        serde_json::from_str::<Value>(text).ok()?.get(key).cloned()
    };
    rooms.sort_by(|a, b| {
        for rule in order {
            let (key, direction) = rule.split_once(':').unwrap_or((rule, "asc"));
            let ordering = if key == "clients" {
                (a.connected + a.reserved_seats).cmp(&(b.connected + b.reserved_seats))
            } else {
                match (metadata_value(a, key), metadata_value(b, key)) {
                    (Some(Value::Number(x)), Some(Value::Number(y))) => x
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&y.as_f64().unwrap_or(0.0)),
                    (x, y) => x.map(|v| v.to_string()).cmp(&y.map(|v| v.to_string())),
                }
            };
            let ordering = if direction == "desc" {
                ordering.reverse()
            } else {
                ordering
            };
            if ordering.is_ne() {
                return ordering;
            }
        }
        a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id))
    });
}

impl MatchmakeState {
    fn reserve(
        &self,
        room_id: &str,
        kind: &str,
        data: &Arc<str>,
        now_ms: u64,
    ) -> Result<SeatReservation, engine_manager::ManagerError> {
        let ticket = self.rooms.reserve_seat_ticket_with(
            room_id,
            now_ms,
            DEFAULT_SEAT_TTL_MS,
            Some(data.clone()),
        )?;
        Ok(SeatReservation {
            room: room_id.to_string(),
            room_id: room_id.to_string(),
            room_type: kind.to_string(),
            ws_port: self.ws_port,
            udp_port: self.udp_port,
            ws_path: format!("/ws/{room_id}"),
            reserved: true,
            seat_token: ticket.token.to_string(),
            udp_credential: self.udp_secret.and_then(|s| s.issue(&ticket.token)),
            predict_wasm: self.predict_wasm.as_deref().map(str::to_owned),
            expires_ms: ticket.expires_ms,
        })
    }

    fn variant_def(&self, kind: &str) -> Option<&RoomVariantDef> {
        self.room_types
            .get(kind)
            .or_else(|| self.room_types.get("default"))
    }

    /// Seat the player in the first matching room of `kind`, if any.
    fn join_existing(
        &self,
        kind: &str,
        options: &Map<String, Value>,
        data: &Arc<str>,
        now_ms: u64,
    ) -> Option<SeatReservation> {
        let def = self.variant_def(kind);
        let mut candidates = self
            .rooms
            .matchable_rooms(kind, &filter_values(def, options));
        sort_rooms(
            &mut candidates,
            def.map(|d| d.sort_by.as_slice()).unwrap_or_default(),
        );
        candidates
            .iter()
            .find_map(|room| self.reserve(&room.id, kind, data, now_ms).ok())
    }

    fn create_and_join(
        &self,
        kind: &str,
        options: &Map<String, Value>,
        data: &Arc<str>,
        now_ms: u64,
    ) -> Result<SeatReservation, Refusal> {
        if !self.may_create() {
            return Err(refuse(
                StatusCode::TOO_MANY_REQUESTS,
                "room creation rate exceeded",
            ));
        }
        let def = self.variant_def(kind);
        // Server-defined options win over what the client asked for.
        let mut room_options = options.clone();
        if let Some(def) = def {
            room_options.extend(def.options.clone());
        }
        let max_clients = def
            .and_then(|d| d.max_clients)
            .unwrap_or(self.default_max_clients);
        // The first room of a type takes the plain name; later ones get a suffix.
        let room_id = if self.rooms.contains(kind) {
            random_room_id(kind).map_err(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, e))?
        } else {
            kind.into()
        };
        self.rooms
            .create_room(room_id.clone(), kind, max_clients, false, now_ms)
            .map_err(|e| refuse(StatusCode::CONFLICT, e))?;
        let filter = filter_values(def, &room_options);
        let json = Value::Object(room_options).to_string();
        self.rooms
            .set_creation_options(&room_id, Some(json.into()), filter);
        self.reserve(&room_id, kind, data, now_ms)
            .map_err(|e| refuse(StatusCode::CONFLICT, e))
    }

    fn matchmake(
        &self,
        method: &str,
        name: &str,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<SeatReservation, Refusal> {
        if !is_valid_room_name(name) {
            return Err(refuse(StatusCode::BAD_REQUEST, "invalid room name"));
        }
        let options = parse_options(body)?;
        let claims = authenticate(&self.auth, headers)?;
        let data: Arc<str> = serde_json::json!({ "options": &options, "auth": claims })
            .to_string()
            .into();
        let now_ms = mono_ns() / 1_000_000;
        let _guard = self
            .matching
            .lock()
            ;
        match method {
            "joinOrCreate" => match self.join_existing(name, &options, &data, now_ms) {
                Some(seat) => Ok(seat),
                None => self.create_and_join(name, &options, &data, now_ms),
            },
            "create" => self.create_and_join(name, &options, &data, now_ms),
            "join" => self
                .join_existing(name, &options, &data, now_ms)
                .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "no matching room")),
            "joinById" => {
                let Some(room) = self.rooms.get(name) else {
                    return Err(refuse(StatusCode::NOT_FOUND, "room not found"));
                };
                self.reserve(name, room.kind(), &data, now_ms)
                    .map_err(|e| refuse(StatusCode::CONFLICT, e))
            }
            _ => Err(refuse(StatusCode::BAD_REQUEST, "unknown matchmake method")),
        }
    }
}

async fn handle_matchmake(
    State(st): State<MatchmakeState>,
    Path((method, name)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match st.matchmake(&method, &name, &headers, &body) {
        Ok(seat) => (StatusCode::OK, Json(seat)).into_response(),
        Err(refusal) => refusal.into_response(),
    }
}

/// Refuse matchmaking requests from an address that makes too many.
async fn limit_address(
    State(limiter): State<Arc<AddressLimiter>>,
    request: Request,
    next: Next,
) -> Response {
    let address = request
        .extensions()
        .get::<ConnectInfo<ClientAddr>>()
        .map(|ConnectInfo(ClientAddr(addr))| addr.ip());
    if request.uri().path().starts_with("/matchmake/")
        && address.is_some_and(|ip| !limiter.allows(ip))
    {
        return (StatusCode::TOO_MANY_REQUESTS, "too many requests").into_response();
    }
    next.run(request).await
}

/// CORS headers for browser clients, including preflight requests.
async fn cors(State(origins): State<Arc<Vec<String>>>, request: Request, next: Next) -> Response {
    let allowed = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|origin| {
            if origins.iter().any(|o| o == "*") {
                Some(HeaderValue::from_static("*"))
            } else {
                let text = origin.to_str().ok()?;
                origins.iter().any(|o| o == text).then(|| origin.clone())
            }
        });
    let mut response = if request.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    if let Some(origin) = allowed {
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("authorization, content-type"),
        );
        headers.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    }
    response
}

async fn consume_seat(
    State(st): State<MatchmakeState>,
    Path(token): Path<String>,
) -> impl IntoResponse {
    let now_ms = mono_ns() / 1_000_000;
    match st.rooms.consume_seat_ticket(&token, now_ms) {
        Ok(room_id) => (
            StatusCode::OK,
            Json(ConsumeResponse {
                room: room_id.to_string(),
                ws_port: st.ws_port,
                udp_port: st.udp_port,
                ok: true,
            }),
        )
            .into_response(),
        Err(err) => (StatusCode::NOT_FOUND, err.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct LobbyQuery {
    /// Sequence number of the last event the caller saw.
    since: Option<u64>,
}

async fn lobby_poll_event(
    State(st): State<MatchmakeState>,
    Query(query): Query<LobbyQuery>,
) -> impl IntoResponse {
    // Subscribe before reading the history so nothing falls in between.
    let mut rx = st.lobby_tx.subscribe();
    if let Some(since) = query.since {
        let missed = st
            .lobby_log
            .lock()
            .events
            .iter()
            .find(|(seq, _)| *seq > since)
            .cloned();
        if let Some((seq, ev)) = missed {
            return lobby_response(seq, ev);
        }
    }
    let next = async {
        loop {
            let (seq, ev) = rx.recv().await.ok()?;
            if query.since.is_none_or(|since| seq > since) {
                return Some((seq, ev));
            }
        }
    };
    match tokio::time::timeout(Duration::from_secs(25), next).await {
        Ok(Some((seq, ev))) => lobby_response(seq, ev),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

fn lobby_response(seq: u64, ev: RoomEvent) -> Response {
    let (kind, room_id, summary) = match ev {
        RoomEvent::Created(s) => ("created", s.id.to_string(), Some(s)),
        RoomEvent::Updated(s) => ("updated", s.id.to_string(), Some(s)),
        RoomEvent::Removed(id) => ("removed", id.to_string(), None),
    };
    let payload = LobbyEventPayload {
        seq,
        kind,
        room_id,
        room: summary.as_ref().map(RoomListing::from_summary),
    };
    (StatusCode::OK, Json(payload)).into_response()
}

#[derive(Deserialize)]
struct RoomsQuery {
    /// Only rooms of this type.
    #[serde(rename = "type")]
    kind: Option<String>,
}

async fn list_rooms(
    State(st): State<MatchmakeState>,
    Query(query): Query<RoomsQuery>,
) -> Json<Vec<RoomListing>> {
    let items = st
        .rooms
        .list_rooms()
        .iter()
        .filter(|s| s.is_listed())
        .map(RoomListing::from_summary)
        .filter(|l| query.kind.as_ref().is_none_or(|kind| &l.variant == kind))
        .collect();
    Json(items)
}

async fn readyz() -> &'static str {
    "ok"
}

async fn metrics(State(state): State<MatchmakeState>) -> String {
    let rooms = state.rooms.list_rooms();
    let total_rooms = rooms.len();
    let total_clients: u32 = rooms.iter().map(|r| r.connected).sum();
    let mut out = format!(
        "# TYPE cyg_rooms_active gauge\ncyg_rooms_active {total_rooms}\n# TYPE cyg_clients_connected gauge\ncyg_clients_connected {total_clients}\n"
    );
    if let Some(telemetry) = &state.telemetry {
        let t = telemetry.summary();
        out.push_str(&format!(
            "# TYPE cyg_ticks_total counter\ncyg_ticks_total {}\n# TYPE cyg_tick_duration_microseconds gauge\ncyg_tick_duration_microseconds{{quantile=\"0.5\"}} {}\ncyg_tick_duration_microseconds{{quantile=\"0.99\"}} {}\ncyg_tick_duration_microseconds{{quantile=\"1\"}} {}\n",
            t.count, t.p50_us, t.p99_us, t.max_us
        ));
    }
    out
}

pub fn matchmake_router(state: MatchmakeState) -> Router {
    let origins = state.cors_origins.clone();
    let limiter = state.address_limit.clone();
    Router::new()
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route("/matchmake/{method}/{room}", post(handle_matchmake))
        .route("/matchmake/consume/{token}", post(consume_seat))
        .route("/matchmake/rooms", get(list_rooms))
        .route("/matchmake/lobby/events", get(lobby_poll_event))
        .layer(middleware::from_fn_with_state(limiter, limit_address))
        // Outermost, so refusals are readable by browsers too.
        .layer(middleware::from_fn_with_state(origins, cors))
        .with_state(state)
}

#[cfg(test)]
mod lobby_unit_tests {
    use super::*;
    use engine_manager::{RoomListingMeta, RoomSummary};

    fn summary(id: &str, private: bool, unlisted: bool) -> RoomSummary {
        RoomSummary {
            id: id.into(),
            variant: "arena".into(),
            connected: 1,
            max_clients: 4,
            locked: false,
            created_ms: 0,
            listing: RoomListingMeta {
                metadata: None,
                private,
                unlisted,
            },
        }
    }

    #[test]
    fn listed_room_passes_and_is_tracked() {
        let set = Mutex::default();
        let ev = public_event(RoomEvent::Created(summary("a", false, false)), &set);
        assert!(matches!(ev, Some(RoomEvent::Created(_))));
        assert!(set.lock().contains("a"));
    }

    #[test]
    fn hidden_room_never_leaks() {
        let set = Mutex::default();
        assert!(public_event(RoomEvent::Created(summary("p", true, false)), &set).is_none());
        assert!(public_event(RoomEvent::Updated(summary("u", false, true)), &set).is_none());
        assert!(public_event(RoomEvent::Removed("p".into()), &set).is_none());
        assert!(set.lock().is_empty());
    }

    #[test]
    fn room_turning_private_is_reported_removed_once() {
        let set = Mutex::default();
        public_event(RoomEvent::Created(summary("a", false, false)), &set);
        let ev = public_event(RoomEvent::Updated(summary("a", true, false)), &set);
        assert!(matches!(ev, Some(RoomEvent::Removed(id)) if id == "a"));
        assert!(public_event(RoomEvent::Updated(summary("a", true, false)), &set).is_none());
    }

    #[test]
    fn removal_of_listed_room_forwards_then_forgets() {
        let set = Mutex::default();
        public_event(RoomEvent::Created(summary("a", false, false)), &set);
        assert!(matches!(
            public_event(RoomEvent::Removed("a".into()), &set),
            Some(RoomEvent::Removed(_))
        ));
        assert!(public_event(RoomEvent::Removed("a".into()), &set).is_none());
    }

    #[test]
    fn options_empty_object_and_errors() {
        assert!(parse_options(b"").unwrap().is_empty());
        assert_eq!(parse_options(b"{\"a\":1}").unwrap().len(), 1);
        assert_eq!(parse_options(b"[1]").unwrap_err().0, StatusCode::BAD_REQUEST);
        assert_eq!(parse_options(b"nope").unwrap_err().0, StatusCode::BAD_REQUEST);
        let big = vec![b' '; MAX_OPTIONS_BYTES + 1];
        assert_eq!(parse_options(&big).unwrap_err().0, StatusCode::PAYLOAD_TOO_LARGE);
    }
}
