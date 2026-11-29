//! WASM host environment limits, state sync caps, and memory quotas.

/// WASM import module namespace name.
pub const ENV_MODULE: &str = "env";

/// Guest/host ABI version checked by `engine-sdk` on `on_create`.
pub const WASM_ABI_VERSION: u32 = 1;

/// Maximum number of navigation grid cells loaded into WASM memory.
pub const MAX_NAV_CELLS: usize = 1024 * 1024;

/// Maximum size of room metadata JSON payload in bytes.
pub const MAX_METADATA_BYTES: usize = 4 * 1024;

/// Maximum number of pending webhooks per WASM room.
pub const MAX_PENDING_WEBHOOKS: usize = 32;

/// Maximum payload size for a single webhook event from WASM guest.
pub const MAX_WEBHOOK_DATA: usize = 64 * 1024;

/// Maximum length of webhook event name string.
pub const MAX_WEBHOOK_EVENT: usize = 128;

/// Maximum number of pending backend WS events per WASM room per tick.
pub const MAX_PENDING_BACKEND: usize = 256;

/// Maximum payload size for a single backend WS event from WASM guest.
pub const MAX_BACKEND_DATA: usize = 64 * 1024;

/// Maximum length of backend WS event name string.
pub const MAX_BACKEND_EVENT: usize = 128;

/// Maximum chunk size allowed for reading guest memory.
pub const MAX_GUEST_READ: usize = 1024 * 1024;

/// Maximum number of outbound messages queued per WASM room.
pub const MAX_OUTBOUND_MESSAGES: usize = 8_192;

/// Maximum cumulative bytes of outbound messages queued per room (8 MB).
pub const MAX_OUTBOUND_BYTES: usize = 8 * 1024 * 1024;

/// Maximum length of a string field in WASM state schema (16 KB).
pub const MAX_FIELD_STRING: usize = 16 * 1024;

/// Maximum pending RPC/request queue depth per room.
pub const MAX_PENDING_REQUESTS: usize = 4_096;

/// Maximum client reconnection grace window in seconds (1 hour).
pub const MAX_RECONNECT_SECONDS: u32 = 3_600;

/// Maximum number of fields per schema entity.
pub const MAX_ENTITY_FIELDS: usize = 65_536;

/// Maximum number of elements in a replicated dynamic collection.
pub const MAX_COLLECTION_ELEMENTS: usize = 65_536;

/// Maximum length of a map key string.
pub const MAX_MAP_KEY: usize = 256;

/// Number of state flushes between unreliable field state refreshes.
pub const UNRELIABLE_REFRESH_FLUSHES: usize = 60;

/// Default transport frame buffer size for state sync flush (48 KB).
pub const FRAME_BYTES: usize = 48 * 1024;

/// AOI hysteresis leave factor (15% boundary margin to prevent flicker).
pub const LEAVE_FACTOR: f32 = 1.15;

/// Spatial hash grid coordinate boundary limit.
pub const MAX_EXTENT: f32 = 1.0e6;

/// Maximum grid cells checked per view radius query.
pub const MAX_CELLS_PER_RADIUS: f32 = 4.0;

/// Maximum number of view graph nodes tracked in WASM state view.
pub const MAX_VIEW_NODES: usize = 4_096;

/// Maximum number of view changes accumulated per frame.
pub const MAX_VIEW_CHANGES: usize = 8_192;
