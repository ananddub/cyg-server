//! RFC 9002 & Gaffer-compliant AIMD (Additive Increase, Multiplicative Decrease)
//! Congestion Controller for virtual UDP/WebRTC datagram connections.

pub use engine_constants::net::{
    AIMD_BACKOFF_FACTOR, INITIAL_CWND_PACKETS, MAX_CWND_PACKETS, MIN_CWND_PACKETS,
    RTT_SPIKE_THRESHOLD_MS,
};

/// Reason triggering a congestion backoff event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CongestionReason {
    /// Packet loss inferred from timeout / RTO expiration.
    PacketLoss,
    /// Round-trip time spiked past the bufferbloat threshold (Gaffer model).
    RttSpike,
    /// Explicit congestion notification or peer signaled backlog.
    ExplicitSignal,
}

/// Congestion state machine defined in RFC 9002 Section 7.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CongestionState {
    /// Probing for available link capacity with exponential growth.
    SlowStart,
    /// Additive increase (+1 packet per RTT window) near link capacity.
    CongestionAvoidance,
    /// Multiplicative decrease (-50%) cooling off following packet loss or bufferbloat.
    Recovery,
}

/// Tunable parameters for AIMD congestion control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AimdConfig {
    /// Initial congestion window in packets (RFC 9002 recommends 10).
    pub initial_cwnd: f32,
    /// Lower bound on congestion window in packets (minimum 2 packets).
    pub min_cwnd: f32,
    /// Upper bound on congestion window in packets (matches SACK bitfield limit).
    pub max_cwnd: f32,
    /// Multiplicative decrease scaling factor on congestion event (RFC 9002 standard: 0.5).
    pub loss_reduction_factor: f32,
    /// Optional smoothed RTT threshold in milliseconds (Gaffer standard: 250ms).
    /// If SRTT spikes above this, early backoff is triggered to prevent router queue bufferbloat.
    pub rtt_congestion_threshold_ms: Option<f64>,
}

impl Default for AimdConfig {
    fn default() -> Self {
        Self {
            initial_cwnd: 10.0,
            min_cwnd: 2.0,
            max_cwnd: 32.0, // Matches 32-packet SACK window
            loss_reduction_factor: 0.5,
            rtt_congestion_threshold_ms: Some(250.0),
        }
    }
}

/// RFC 9002 / Gaffer AIMD Congestion Controller.
#[derive(Debug, Clone, PartialEq)]
pub struct AimdController {
    config: AimdConfig,
    state: CongestionState,
    cwnd: f32,
    ssthresh: f32,
    recovery_start_time_ms: u64,
    last_congestion_event_ms: u64,
}

impl Default for AimdController {
    fn default() -> Self {
        Self::new(AimdConfig::default())
    }
}

impl AimdController {
    /// Create a new AIMD congestion controller with the given configuration.
    pub fn new(config: AimdConfig) -> Self {
        let initial_cwnd = config.initial_cwnd.clamp(config.min_cwnd, config.max_cwnd);
        Self {
            config,
            state: CongestionState::SlowStart,
            cwnd: initial_cwnd,
            ssthresh: config.max_cwnd,
            recovery_start_time_ms: 0,
            last_congestion_event_ms: 0,
        }
    }

    /// Current congestion window as a floating point number of packets.
    #[inline]
    pub fn cwnd(&self) -> f32 {
        self.cwnd
    }

    /// Current congestion window clamped to an integer number of packets.
    #[inline]
    pub fn cwnd_packets(&self) -> u16 {
        self.cwnd.floor().clamp(self.config.min_cwnd, self.config.max_cwnd) as u16
    }

    /// Slow start threshold in packets.
    #[inline]
    pub fn ssthresh(&self) -> f32 {
        self.ssthresh
    }

    /// Current congestion control state.
    #[inline]
    pub fn state(&self) -> CongestionState {
        self.state
    }

    /// Whether the controller is currently in congestion recovery.
    #[inline]
    pub fn in_recovery(&self) -> bool {
        self.state == CongestionState::Recovery
    }

    /// Inform the controller that a packet sent at `sent_time_ms` was acknowledged at `now_ms`.
    /// `rtt_sample_ms` is the instantaneous sample and `srtt_ms` is the smoothed moving average.
    pub fn on_packet_acked(
        &mut self,
        sent_time_ms: u64,
        now_ms: u64,
        rtt_sample_ms: Option<f64>,
        srtt_ms: Option<f64>,
    ) {
        // Gaffer model: detect bufferbloat spike when latency deviates significantly above baseline
        if let (Some(threshold), Some(rtt)) = (self.config.rtt_congestion_threshold_ms, rtt_sample_ms) {
            let is_spike = match srtt_ms {
                Some(srtt) => rtt > threshold && rtt > (srtt * 1.5 + 50.0),
                None => rtt > threshold,
            };
            if is_spike {
                self.on_congestion_event(now_ms, CongestionReason::RttSpike);
                return;
            }
        }

        // RFC 9002 B.5: Check if this packet was sent after the start of recovery.
        // Packets sent before or during recovery do not expand the congestion window.
        if self.state == CongestionState::Recovery {
            if sent_time_ms > self.recovery_start_time_ms {
                // Exit recovery once packets sent after the congestion event are acknowledged
                self.state = if self.cwnd < self.ssthresh {
                    CongestionState::SlowStart
                } else {
                    CongestionState::CongestionAvoidance
                };
            } else {
                return;
            }
        }

        match self.state {
            CongestionState::SlowStart => {
                // Exponential increase: +1 packet per acknowledged packet
                self.cwnd = (self.cwnd + 1.0).min(self.config.max_cwnd);
                if self.cwnd >= self.ssthresh {
                    self.state = CongestionState::CongestionAvoidance;
                }
            }
            CongestionState::CongestionAvoidance => {
                // Additive increase: +1 packet per RTT (+1 / cwnd per acked packet)
                if self.cwnd > 0.0 {
                    let increment = 1.0 / self.cwnd;
                    self.cwnd = (self.cwnd + increment).min(self.config.max_cwnd);
                }
            }
            CongestionState::Recovery => {}
        }
    }

    /// Trigger a multiplicative decrease congestion event (loss, timeout, or RTT spike).
    pub fn on_congestion_event(&mut self, now_ms: u64, _reason: CongestionReason) {
        // RFC 9002 B.6: Do not react to congestion if already in recovery
        // (prevents collapsing cwnd multiple times within a single RTT)
        if self.state == CongestionState::Recovery && now_ms <= self.recovery_start_time_ms + 100 {
            return;
        }

        self.recovery_start_time_ms = now_ms;
        self.last_congestion_event_ms = now_ms;
        self.state = CongestionState::Recovery;

        // Multiplicative decrease: ssthresh = max(min_cwnd, cwnd * factor)
        self.ssthresh = (self.cwnd * self.config.loss_reduction_factor).max(self.config.min_cwnd);
        self.cwnd = self.ssthresh;
    }

    /// Reset congestion controller to initial conditions.
    pub fn reset(&mut self) {
        let initial_cwnd = self.config.initial_cwnd.clamp(self.config.min_cwnd, self.config.max_cwnd);
        self.state = CongestionState::SlowStart;
        self.cwnd = initial_cwnd;
        self.ssthresh = self.config.max_cwnd;
        self.recovery_start_time_ms = 0;
        self.last_congestion_event_ms = 0;
    }
}
