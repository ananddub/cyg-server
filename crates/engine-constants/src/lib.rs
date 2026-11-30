//! Centralized tuning constants, physical bounds, protocol limits, and default configurations.
//!
//! Provides a single source of truth across all engine crates with zero runtime overhead
//! and zero external dependencies. Each crate's constants are cleanly namespaced under its
//! respective domain module.

pub mod bus;
pub mod config;
pub mod core;
pub mod manager;
pub mod net;
pub mod physics;
pub mod schema;
pub mod sdk;
pub mod server;
pub mod signaling;
pub mod wasm;
pub mod webrtc;

// Common re-exports for convenience
pub use bus::*;
pub use config::*;
pub use core::*;
pub use manager::*;
pub use net::*;
pub use physics::*;
pub use schema::*;
pub use sdk::*;
pub use server::*;
pub use signaling::*;
pub use wasm::*;
pub use webrtc::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_mtu_and_overhead_invariants() {
        assert!(DEFAULT_MAX_PACKET_BYTES >= 576);
        assert!(
            IP_UDP_HEADER_OVERHEAD_BYTES + BATCH_PREAMBLE_BYTES + SAFETY_MARGIN_BYTES
                < DEFAULT_MAX_PACKET_BYTES
        );
        assert!(DEFAULT_MAX_ENTITIES_PER_PACKET > 0);
        assert_eq!(webrtc::MAX_FRAME, DEFAULT_MAX_PACKET_BYTES);
        assert!(webrtc::SECURE_OVERHEAD_BYTES < webrtc::MAX_FRAME);
    }

    #[test]
    fn congestion_control_ordering() {
        assert!(MIN_CWND_PACKETS > 0);
        assert!(INITIAL_CWND_PACKETS >= MIN_CWND_PACKETS);
        assert!(MAX_CWND_PACKETS >= INITIAL_CWND_PACKETS);
        assert!(AIMD_BACKOFF_FACTOR > 0.0 && AIMD_BACKOFF_FACTOR < 1.0);
        assert!(RTT_SPIKE_THRESHOLD_MS > 0.0);
    }

    #[test]
    fn transport_tokens_distinct_and_ordered() {
        assert_ne!(UDP_TOKEN_ID, WS_LISTENER_TOKEN_ID);
        assert!(WS_PEER_TOKEN_BASE > WS_LISTENER_TOKEN_ID);
        assert!(WS_MAX_WRITE_BUFFER_BYTES >= WS_MAX_MESSAGE_BYTES);
        assert!(QUIC_MAX_STREAM_MESSAGE > 0);
        assert!(!NET_STATS_INTERVAL.is_zero());
    }

    #[test]
    fn damage_and_bone_invariants() {
        assert!(HEADSHOT_DAMAGE_MULTIPLIER > CHEST_DAMAGE_MULTIPLIER);
        assert!(CHEST_DAMAGE_MULTIPLIER > LIMB_DAMAGE_MULTIPLIER);
        assert!(LIMB_DAMAGE_MULTIPLIER > 0.0);
        let bones = [
            BONE_ROOT, BONE_PELVIS, BONE_SPINE, BONE_CHEST, BONE_NECK, BONE_HEAD,
            BONE_LEFT_UPPER_ARM, BONE_LEFT_FOREARM, BONE_RIGHT_UPPER_ARM,
            BONE_RIGHT_FOREARM, BONE_LEFT_THIGH, BONE_LEFT_CALF, BONE_RIGHT_THIGH,
            BONE_RIGHT_CALF,
        ];
        for (i, b) in bones.iter().enumerate() {
            assert_eq!(*b as usize, i, "bone ids must be contiguous from 0");
        }
        assert!(DEFAULT_HISTORY_SECONDS > 0.0);
        assert!(DEFAULT_SKELETON_HISTORY_CAPACITY > 0);
        assert!(STALE_TICKS > 0.0);
        assert!(MAX_HITBOXES > 0 && MAX_WALLS > 0 && MAX_REWIND_ENTITIES > 0);
        assert_eq!(physics::MAX_WALLS, core::MAX_WALLS);
    }

    #[test]
    fn schema_invariants() {
        assert!(OWNER_ENTITY_PRIORITY > 1.0);
        assert!(DEFAULT_SNAPSHOT_HISTORY_CAPACITY > 0);
        assert!(MAX_SNAPSHOT_BYTES > 0 && MAX_SNAPSHOT_BYTES <= u32::MAX as usize);
    }

    #[test]
    fn bus_capacities_nonzero_and_limits_ordered() {
        for cap in [
            COMMAND_CAP, WEBHOOK_CAP, BACKEND_CAP, STATUS_CAP, RELOAD_CAP, MAP_RELOAD_CAP,
            SETTINGS_CAP, EVENT_CAP, MATCH_CAP, SNAPSHOT_CAP, FETCH_CAP, OWNERSHIP_CAP,
            SEAT_CAP, STAT_CAP, VOICE_CMD_CAP,
        ] {
            assert!(cap > 0);
        }
        assert!(DELTA_HARD_LIMIT > DELTA_SOFT_LIMIT);
        assert!(MAX_INPUT_BYTES > 0);
    }

    #[test]
    fn wasm_limits_consistent() {
        assert!(WASM_ABI_VERSION > 0);
        assert!(!ENV_MODULE.is_empty());
        assert!(MAX_WEBHOOK_DATA <= MAX_GUEST_READ);
        assert!(MAX_BACKEND_DATA <= MAX_GUEST_READ);
        assert!(MAX_FIELD_STRING <= MAX_GUEST_READ);
        assert!(MAX_OUTBOUND_BYTES >= MAX_WEBHOOK_DATA);
        assert!(MAX_OUTBOUND_MESSAGES > 0 && MAX_PENDING_WEBHOOKS > 0);
        assert!(MAX_PENDING_BACKEND > 0 && MAX_PENDING_REQUESTS > 0);
        assert!(MAX_WEBHOOK_EVENT > 0 && MAX_BACKEND_EVENT > 0 && MAX_MAP_KEY > 0);
        assert!(MAX_ENTITY_FIELDS > 0 && MAX_COLLECTION_ELEMENTS > 0);
        assert!(LEAVE_FACTOR > 1.0);
        assert!(MAX_EXTENT > 0.0 && MAX_CELLS_PER_RADIUS > 0.0);
        assert!(FRAME_BYTES > 0 && UNRELIABLE_REFRESH_FLUSHES > 0);
        assert!(MAX_VIEW_NODES > 0 && MAX_VIEW_CHANGES > 0 && MAX_NAV_CELLS > 0);
        assert!(MAX_METADATA_BYTES > 0 && MAX_RECONNECT_SECONDS > 0);
        assert!(MAX_BLAST_HITS > 0);
    }

    #[test]
    fn sdk_wire_codes_unique() {
        assert_ne!(OP_UPSERT, OP_REMOVE);
        let kinds = [KIND_I32, KIND_F32, KIND_BOOL, KIND_STR];
        let tags = [TAG_STATE, TAG_MESSAGE, TAG_STATE_TIMED];
        for (i, a) in kinds.iter().enumerate() {
            assert!(*a != 0);
            assert!(kinds[i + 1..].iter().all(|b| b != a));
        }
        for (i, a) in tags.iter().enumerate() {
            assert!(*a != 0);
            assert!(tags[i + 1..].iter().all(|b| b != a));
        }
    }

    #[test]
    fn server_invariants() {
        assert!(DEFAULT_SEAT_TTL_MS > 0 && MATCH_SEAT_TTL_MS > 0);
        assert!(MAX_COMMAND_BACKLOG >= TARGET_COMMAND_BACKLOG);
        assert!(TARGET_COMMAND_BACKLOG > 0);
        assert!(MAX_COMMANDS_PER_TICK > 0 && MAX_COMMAND_CREDIT > 0);
        assert!(DEFAULT_CREATE_BURST >= DEFAULT_CREATE_RPS);
        assert!(DEFAULT_GROUP_SIZE >= 1 && DEFAULT_MAX_WAIT_TICKS > 0);
        assert!(!DEFAULT_MATCH_ROOM.is_empty());
        assert!(MAX_CONSECUTIVE_TRAPS > 0);
        assert_eq!(BACKEND_POLL_INTERVAL, WEBHOOK_POLL_INTERVAL);
        assert!(!WEBHOOK_POLL_INTERVAL.is_zero());
        assert!(MAX_TOKEN_LEN > 0 && MAX_JOIN_OPTIONS_BYTES > 0 && MAX_RESPONSE_BYTES > 0);
        assert!(NET_MAX_HANDSHAKES > 0 && HANDSHAKE_TTL_MS > 0 && RX_BATCH > 0);
        assert!(MAX_TRACKED_ADDRESSES > 0 && LOBBY_HISTORY_SIZE > 0 && RTT_WINDOW > 0);
        assert!(FAREWELL_COPIES > 0 && MAX_QUEUED_MESSAGES > 0 && MAX_PING_BYTES > 0);
        assert!(MAX_PENDING_POSITIONS > 0 && GC_INTERVAL_MS > 0 && PROBE_CHECK_MS > 0);
        assert!(PROBE_GIVE_UP_MS > PROBE_CHECK_MS);
        assert!(REFUSED_RETRY_MS > 0 && UNBOUND_IDLE_TIMEOUT_MS > 0 && KICK_BAN_MS > 0);
        assert!(RTT_REPORT_INTERVAL_MS > 0);
        assert!(MAX_WINDOW_SECONDS > 0);
        assert_ne!(CURRENT_KEY_ID, PREVIOUS_KEY_ID);
        assert!(!DEV_SEAT_SECRET.is_empty());
        assert!(MAX_ROOM_NAME_LEN > 0);
    }

    #[test]
    fn close_codes_distinct_and_in_range() {
        let codes = [CLOSE_CONSENTED, CLOSE_KICKED, CLOSE_GOING_AWAY, CLOSE_REFUSED, CLOSE_FAILED];
        for (i, a) in codes.iter().enumerate() {
            assert!(codes[i + 1..].iter().all(|b| b != a));
        }
        // Application-defined codes live in 4000..=4999; others are RFC 6455 standard.
        assert!((4000..5000).contains(&CLOSE_CONSENTED));
        assert!((4000..5000).contains(&CLOSE_KICKED));
        assert!(CLOSE_GOING_AWAY < 3000 && CLOSE_REFUSED < 3000 && CLOSE_FAILED < 3000);
    }

    #[test]
    fn signaling_invariants() {
        assert!(MAX_HANDSHAKES > 0 && MAX_SIGNAL_PEERS > 0 && SERVER_SINK_CAPACITY > 0);
        assert!(!HANDSHAKE_TIMEOUT.is_zero());
        assert!(MAX_ID_LEN > 0 && MAX_SIGNAL_BYTES > MAX_ID_LEN);
    }

    #[test]
    fn webrtc_protocol_invariants() {
        assert!(SEND_WINDOW > 0 && MAX_BACKLOG >= SEND_WINDOW as usize);
        assert!(MAX_FRAGMENTS > 0 && MAX_PENDING_MESSAGES > 0);
        assert!(FRAGMENT_TTL_MS > 0 && GAP_TIMEOUT_MS > FRAGMENT_TTL_MS);
        assert!(DEFAULT_MAX_RETRIES > 0 && MAX_BACKOFF_MS > 0 && TIMER_GRANULARITY_MS > 0.0);
        assert!(MAX_COMMAND_BYTES > 0 && MAX_COMMANDS_PER_FRAME > 0);
        assert!(MAX_COMMANDS_PER_FRAME * MAX_COMMAND_BYTES < webrtc::MAX_FRAME);
        assert_ne!(HEARTBEAT_NONCE, CLOCK_NONCE);
        assert!(LEN_SCALE > 0.0 && ANGLE_SCALE > 0.0);
        // Secure envelope.
        let ty = [SECURE_HELLO, SECURE_WELCOME, SECURE_DATA];
        for (i, a) in ty.iter().enumerate() {
            assert!(ty[i + 1..].iter().all(|b| b != a));
        }
        assert_eq!(SECURE_OVERHEAD_BYTES, DATA_HEADER_BYTES + TAG_BYTES);
        assert_eq!(MAX_TICKET_BYTES, NONCE_BYTES + KEY_BYTES + MAX_TOKEN_BYTES + TAG_BYTES);
        assert_eq!(KEY_BYTES, 32);
        assert_eq!(NONCE_BYTES, 12);
        assert!(REPLAY_WINDOW_SIZE > 0 && REPLAY_WINDOW_SIZE.is_power_of_two());
        assert!(!TICKET_CONTEXT.is_empty() && !HELLO_CONTEXT.is_empty() && !WELCOME_CONTEXT.is_empty());
        assert!(TICKET_CONTEXT != HELLO_CONTEXT && HELLO_CONTEXT != WELCOME_CONTEXT);
    }
}
