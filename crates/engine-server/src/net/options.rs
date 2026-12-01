use engine_config::LimitsConfig;
use engine_webrtc_protocol::secure::UdpSecret;

/// Admission rules and resource limits of the network thread.
#[derive(Debug, Clone, Copy)]
pub struct PumpOptions {
    /// Refuse peers that do not present a matchmaking seat token.
    pub require_seat_ticket: bool,
    /// Connections tracked at once, across all transports.
    pub max_peers: usize,
    /// Which addresses are limited, and to how many connections each.
    pub limits: LimitsConfig,
    /// Opens the credentials of encrypted UDP; without it there is none.
    pub udp_secret: Option<UdpSecret>,
    /// Ignore raw UDP that is not encrypted.
    pub require_udp_encryption: bool,
    /// The simulation's ticks a second, told to joining clients; `0` for unknown.
    pub tick_rate: u16,
    /// Voice frames accepted from one peer per second (Opus at 20 ms sends 50).
    pub voice_packets_per_sec: u32,
    /// Silence after which a seated peer is dropped. WebSocket peers are pinged
    /// well within it.
    pub idle_timeout_ms: u64,
    /// The shorter limit for raw UDP and WebSocket peers that send automatic
    /// heartbeats, whose silence therefore means they are gone.
    pub heartbeat_idle_ms: u64,
    /// Roughly how often each peer's round trip is sampled. The spacing varies a
    /// little so that samples do not lock to a client's frame rate.
    pub rtt_probe_ms: u64,
    /// Public IP announced as an extra WebRTC ICE host candidate (1:1 NAT).
    pub public_ip: Option<std::net::IpAddr>,
}

impl Default for PumpOptions {
    fn default() -> Self {
        Self {
            require_seat_ticket: false,
            max_peers: 10_000,
            limits: LimitsConfig::default(),
            udp_secret: None,
            require_udp_encryption: false,
            tick_rate: 0,
            voice_packets_per_sec: 100,
            idle_timeout_ms: 30_000,
            heartbeat_idle_ms: 10_000,
            rtt_probe_ms: 1_000,
            public_ip: None,
        }
    }
}
