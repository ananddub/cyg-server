/// Admission rules and resource limits of the network thread.
#[derive(Debug, Clone, Copy)]
pub struct PumpOptions {
    /// Refuse peers that do not present a matchmaking seat token.
    pub require_seat_ticket: bool,
    /// Connections tracked at once, across all transports.
    pub max_peers: usize,
    /// Voice frames accepted from one peer per second (Opus at 20 ms sends 50).
    pub voice_packets_per_sec: u32,
}

impl Default for PumpOptions {
    fn default() -> Self {
        Self {
            require_seat_ticket: false,
            max_peers: 10_000,
            voice_packets_per_sec: 100,
        }
    }
}
