/// Admission rules and resource limits of the network thread.
#[derive(Debug, Clone, Copy)]
pub struct PumpOptions {
    /// Refuse peers that do not present a matchmaking seat token.
    pub require_seat_ticket: bool,
    /// Connections tracked at once, across all transports.
    pub max_peers: usize,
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
}

impl Default for PumpOptions {
    fn default() -> Self {
        Self {
            require_seat_ticket: false,
            max_peers: 10_000,
            voice_packets_per_sec: 100,
            idle_timeout_ms: 30_000,
            heartbeat_idle_ms: 10_000,
            rtt_probe_ms: 1_000,
        }
    }
}
