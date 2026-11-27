//! Joining, reconnecting and leaving, with no I/O and no clock of its own.
//!
//! The host reports what happened ([`Session::start`], [`Session::closed`],
//! [`Session::heard`], [`Session::tick`], [`Session::leave`]), passing the current time in
//! milliseconds from any monotonic clock, and then carries out the queued
//! [`Action`]s. [`Session::deadline`] says when to call [`Session::tick`] next.
//!
//! Server packets are fed to `ClientState`, which tells its session when the seat
//! is confirmed.

use std::collections::VecDeque;

/// How long the server has to confirm a seat.
pub const JOIN_TIMEOUT_MS: u64 = 10_000;
/// Ping nonce of heartbeats, whose replies are not reported to the application.
pub use engine_webrtc_protocol::HEARTBEAT_NONCE;
/// Frames kept while reconnecting; later ones are discarded.
pub const MAX_QUEUED_SENDS: usize = 256;

pub const CLOSE_NORMAL: u32 = 1000;
/// The connection was lost without a word.
pub const CLOSE_ABNORMAL: u32 = 1006;
/// Close code of a deliberate leave.
pub const CLOSE_CONSENTED: u32 = 4000;
/// Close code of a player removed by the server.
pub const CLOSE_KICKED: u32 = 4001;
/// Reported when every reconnection attempt failed.
pub const CLOSE_RECONNECT_FAILED: u32 = 4003;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    pub enabled: bool,
    pub max_retries: u32,
    /// Pause before the first attempt; it doubles for each further one.
    pub min_delay_ms: u32,
    pub max_delay_ms: u32,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            max_retries: 5,
            min_delay_ms: 500,
            max_delay_ms: 8000,
        }
    }
}

impl ReconnectPolicy {
    /// Pause before attempt number `attempt`, counted from zero.
    pub fn delay_ms(&self, attempt: u32) -> u64 {
        u64::from(self.min_delay_ms)
            .saturating_mul(1 << attempt.min(32))
            .min(u64::from(self.max_delay_ms))
    }
}

/// Liveness checks for transports that cannot tell when a connection died.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heartbeat {
    /// How often to ping while seated.
    pub interval_ms: u32,
    /// Silence after which the connection counts as lost.
    pub timeout_ms: u32,
}

impl Default for Heartbeat {
    fn default() -> Self {
        Self {
            interval_ms: 1_000,
            timeout_ms: 5_000,
        }
    }
}

/// Something for the host to do or to announce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Open a new connection to the same address and report what happens on it.
    Open,
    /// Close the current connection and report nothing more from it.
    Abandon,
    /// Close the connection to leave the room. A consented leave frees the seat.
    Close { consented: bool },
    /// A frame held while reconnecting, to be sent now.
    Send(Vec<u8>),
    /// Send a ping, so that the server and this side keep hearing each other.
    Ping,
    /// The seat is confirmed for the first time.
    Joined,
    /// The seat is confirmed again over a new connection.
    Reconnected,
    /// The connection was lost; attempts to resume the seat follow.
    Dropped { code: u32 },
    /// A join or reconnection attempt failed; `code` is `0` if it timed out.
    AttemptFailed { code: u32 },
    /// The room is over.
    Left { code: u32 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    /// Nothing under way: not started, failed, or connected without `start`.
    #[default]
    Idle,
    Joining {
        deadline: u64,
    },
    Joined,
    /// Pausing before an automatic attempt.
    Waiting {
        until: u64,
        attempt: u32,
    },
    /// `attempt` is set for automatic attempts, which are followed by others.
    Rejoining {
        deadline: u64,
        attempt: Option<u32>,
    },
    /// Leaving; the connection has not reported its close yet.
    Closing,
    Left,
}

#[derive(Default)]
pub struct Session {
    policy: ReconnectPolicy,
    /// Whether the host knows an address to reconnect to.
    resumable: bool,
    phase: Phase,
    actions: VecDeque<Action>,
    held: VecDeque<Vec<u8>>,
    heartbeat: Option<Heartbeat>,
    /// When anything last arrived, and when the last ping was asked for.
    heard_at: u64,
    pinged_at: u64,
}

impl Session {
    /// A connection is open or opening; wait for the seat to be confirmed.
    pub fn start(&mut self, policy: ReconnectPolicy, resumable: bool, now: u64) {
        self.policy = policy;
        self.resumable = resumable;
        self.phase = Phase::Joining {
            deadline: now.saturating_add(JOIN_TIMEOUT_MS),
        };
        self.heard_at = now;
    }

    /// Check liveness while seated. Leave unset if the transport reports closes.
    pub fn set_heartbeat(&mut self, heartbeat: Option<Heartbeat>) {
        self.heartbeat = heartbeat;
    }

    /// Something arrived from the server.
    pub fn heard(&mut self, now: u64) {
        self.heard_at = now;
    }

    /// The server confirmed the seat.
    pub fn joined(&mut self) {
        match self.phase {
            Phase::Idle | Phase::Joining { .. } => {
                self.phase = Phase::Joined;
                self.actions.push_back(Action::Joined);
                self.first_ping();
            }
            Phase::Rejoining { .. } => {
                self.phase = Phase::Joined;
                self.actions.extend(self.held.drain(..).map(Action::Send));
                self.actions.push_back(Action::Reconnected);
                self.first_ping();
            }
            _ => {}
        }
    }

    /// The current connection closed with `code`.
    pub fn closed(&mut self, code: u32, now: u64) {
        match self.phase {
            Phase::Joining { .. } => {
                self.phase = Phase::Idle;
                self.actions.push_back(Action::AttemptFailed { code });
            }
            Phase::Rejoining { attempt, .. } => {
                self.actions.push_back(Action::AttemptFailed { code });
                self.after_failure(attempt, now);
            }
            Phase::Joined => {
                let deliberate = matches!(code, CLOSE_NORMAL | CLOSE_CONSENTED | CLOSE_KICKED);
                if !deliberate && self.resumable && self.policy.enabled {
                    self.actions.push_back(Action::Dropped { code });
                    self.schedule(0, now);
                } else {
                    self.phase = Phase::Idle;
                    self.actions.push_back(Action::Left { code });
                }
            }
            Phase::Idle => self.actions.push_back(Action::Left { code }),
            Phase::Closing => {
                self.phase = Phase::Left;
                self.actions.push_back(Action::Left { code });
            }
            // There is no connection whose close could matter.
            Phase::Waiting { .. } | Phase::Left => {}
        }
    }

    /// Act on elapsed time. `true` if a reconnection attempt started.
    pub fn tick(&mut self, now: u64) -> bool {
        match self.phase {
            Phase::Joining { deadline } if now >= deadline => {
                self.phase = Phase::Idle;
                self.actions.push_back(Action::Abandon);
                self.actions.push_back(Action::AttemptFailed { code: 0 });
            }
            Phase::Rejoining { deadline, attempt } if now >= deadline => {
                self.actions.push_back(Action::Abandon);
                self.actions.push_back(Action::AttemptFailed { code: 0 });
                self.after_failure(attempt, now);
            }
            Phase::Waiting { until, attempt } if now >= until => {
                self.attempt(Some(attempt), now);
                return true;
            }
            Phase::Joined => {
                if let Some(heartbeat) = self.heartbeat {
                    self.check_liveness(heartbeat, now);
                }
            }
            _ => {}
        }
        false
    }

    /// Try to resume the seat now. `false` if there is no address or the room
    /// was left.
    pub fn reconnect(&mut self, now: u64) -> bool {
        let attempt = match self.phase {
            Phase::Closing | Phase::Left => return false,
            Phase::Waiting { attempt, .. } => Some(attempt),
            Phase::Rejoining { attempt, .. } => {
                self.actions.push_back(Action::Abandon);
                attempt
            }
            Phase::Joining { .. } | Phase::Joined => {
                self.actions.push_back(Action::Abandon);
                None
            }
            Phase::Idle => None,
        };
        self.resumable = true;
        self.attempt(attempt, now);
        true
    }

    /// Leave the room.
    pub fn leave(&mut self, consented: bool) {
        let code = if consented {
            CLOSE_CONSENTED
        } else {
            CLOSE_NORMAL
        };
        let phase = self.phase;
        if matches!(phase, Phase::Closing | Phase::Left) {
            return;
        }
        // Whatever was still to be done no longer applies.
        self.actions.clear();
        self.held.clear();
        match phase {
            // No connection will report a close, so the end is announced here.
            Phase::Waiting { .. } => {
                self.phase = Phase::Left;
                self.actions.push_back(Action::Left { code });
            }
            Phase::Rejoining { .. } => {
                self.phase = Phase::Left;
                self.actions.push_back(Action::Close { consented });
                self.actions.push_back(Action::Left { code });
            }
            _ => {
                self.phase = Phase::Closing;
                self.actions.push_back(Action::Close { consented });
            }
        }
    }

    /// Whether a join or reconnection attempt is waiting for the server.
    pub fn is_awaiting_seat(&self) -> bool {
        matches!(self.phase, Phase::Joining { .. } | Phase::Rejoining { .. })
    }

    /// Whether the seat is confirmed and the connection in use.
    pub fn is_seated(&self) -> bool {
        matches!(self.phase, Phase::Joined)
    }

    /// Whether outgoing frames must be held instead of sent.
    pub fn is_holding(&self) -> bool {
        matches!(self.phase, Phase::Waiting { .. } | Phase::Rejoining { .. })
    }

    /// Keep a frame until the seat is confirmed again. `false` if it should be
    /// sent right away instead.
    pub fn hold(&mut self, frame: &[u8]) -> bool {
        if !self.is_holding() {
            return false;
        }
        if self.held.len() < MAX_QUEUED_SENDS {
            self.held.push_back(frame.to_vec());
        }
        true
    }

    /// When [`Self::tick`] has something to do, if ever.
    pub fn deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::Joining { deadline } | Phase::Rejoining { deadline, .. } => Some(deadline),
            Phase::Waiting { until, .. } => Some(until),
            Phase::Joined => self.heartbeat.map(|heartbeat| {
                let ping = self.pinged_at + u64::from(heartbeat.interval_ms);
                ping.min(self.heard_at + u64::from(heartbeat.timeout_ms))
            }),
            _ => None,
        }
    }

    pub fn peek_action(&self) -> Option<&Action> {
        self.actions.front()
    }

    pub fn pop_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    /// Ping as soon as seated: it tells the server that silence from this client
    /// will mean it is gone.
    fn first_ping(&mut self) {
        if self.heartbeat.is_some() {
            self.actions.push_back(Action::Ping);
        }
    }

    fn check_liveness(&mut self, heartbeat: Heartbeat, now: u64) {
        if now.saturating_sub(self.heard_at) >= u64::from(heartbeat.timeout_ms) {
            self.actions.push_back(Action::Abandon);
            self.closed(CLOSE_ABNORMAL, now);
        } else if now.saturating_sub(self.pinged_at) >= u64::from(heartbeat.interval_ms) {
            self.pinged_at = now;
            self.actions.push_back(Action::Ping);
        }
    }

    fn attempt(&mut self, attempt: Option<u32>, now: u64) {
        self.heard_at = now;
        self.phase = Phase::Rejoining {
            deadline: now.saturating_add(JOIN_TIMEOUT_MS),
            attempt,
        };
        self.actions.push_back(Action::Open);
    }

    /// Wait for automatic attempt `attempt`, or give up if none are left.
    fn schedule(&mut self, attempt: u32, now: u64) {
        if attempt >= self.policy.max_retries {
            self.held.clear();
            self.phase = Phase::Idle;
            self.actions.push_back(Action::Left {
                code: CLOSE_RECONNECT_FAILED,
            });
        } else {
            self.phase = Phase::Waiting {
                until: now.saturating_add(self.policy.delay_ms(attempt)),
                attempt,
            };
        }
    }

    fn after_failure(&mut self, attempt: Option<u32>, now: u64) {
        match attempt {
            Some(attempt) => self.schedule(attempt.saturating_add(1), now),
            None => {
                self.held.clear();
                self.phase = Phase::Idle;
            }
        }
    }
}
