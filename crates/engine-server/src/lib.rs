//! Authoritative game host, pinned simulation loop, pinned `mio` UDP pump, and watchdog.

pub mod auth;
pub mod backend_ws;
#[cfg(test)]
mod command_tests;
mod commands;
pub mod error;
pub mod host;
pub mod matchmake;
pub mod net;
pub mod rooms;
pub mod sim;
pub mod webhook;

/// Empty JSON object, the payload of backend events that carry no data.
pub(crate) const EMPTY_JSON: &[u8] = b"{}";

/// Internals exposed for the integration tests (`tests/chaos_sim.rs`); not a stable API.
#[doc(hidden)]
pub mod testkit {
    pub use crate::commands::CommandQueue;
}

pub use error::ServerError;
pub use host::GameHost;

#[cfg(feature = "tracy")]
pub fn tracy_layer<S>() -> tracing_tracy::TracyLayer<tracing_tracy::DefaultConfig>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    tracing_tracy::TracyLayer::default()
}
pub use net::{PacketKind, classify_packet, run_mio_udp_pump};

#[cfg(test)]
mod backend_ws_tests;
#[cfg(test)]
mod feature_tests;
#[cfg(test)]
mod flows_transport_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod rtt_tests;
#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod udp_session_tests;
#[cfg(test)]
mod ws_session_tests;

#[cfg(test)]
mod wire_frame_tests {
    use bytes::BufMut;
    use engine_webrtc_protocol::state::tag;

    #[test]
    fn empty_json_is_valid_object() {
        let v: serde_json::Value = serde_json::from_slice(crate::EMPTY_JSON).unwrap();
        assert!(v.as_object().unwrap().is_empty());
    }

    #[test]
    fn put_encoding_matches_le_bytes() {
        let (n, t) = (0xAABBCCDDu32, 0x01020304u32);
        let mut f = Vec::new();
        f.put_u8(tag::COMMAND_ACK);
        f.put_u32_le(n);
        f.put_u32_le(t);
        let mut old = vec![tag::COMMAND_ACK];
        old.extend_from_slice(&n.to_le_bytes());
        old.extend_from_slice(&t.to_le_bytes());
        assert_eq!(f, old);

        let mut j = Vec::new();
        j.put_u8(tag::JOINED);
        j.put_i32_le(-5);
        j.put_u16_le(60);
        assert_eq!(j.len(), 7);
        assert_eq!(&j[1..5], &(-5i32).to_le_bytes());
        assert_eq!(&j[5..], &60u16.to_le_bytes());
    }
}
