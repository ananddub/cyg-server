//! Numbered player commands: what the player did in one client tick. They are
//! sent unreliably, each frame repeating those not yet acknowledged, and the
//! server answers with the number it has processed up to.

use std::collections::VecDeque;

use engine_webrtc_protocol::{MAX_COMMAND_BYTES, MAX_COMMANDS_PER_FRAME, encode_commands};
use smallvec::SmallVec;

use super::protocol::OPCODE_COMMAND;
use super::{ClientEvent, ClientState};

/// Unacknowledged commands remembered, two seconds at 60 a second.
const MAX_PENDING: usize = 128;
/// Largest world snapshot kept with a command (see [`ClientState::command_with_ctx`]).
pub const MAX_WORLD_BYTES: usize = 4096;
/// Commands a frame repeats unless told otherwise.
const DEFAULT_REDUNDANCY: usize = 6;
/// Shortest wait before unacknowledged commands are sent once more.
const MIN_RESEND_MS: f64 = 100.0;

pub(super) struct Commands {
    /// Number of the latest command; they keep counting across reconnections.
    latest: u32,
    /// Not yet acknowledged, oldest first, with consecutive numbers.
    pub(super) pending: VecDeque<(u32, SmallVec<[u8; 32]>)>,
    /// The client-only context each pending command was issued with, in lockstep
    /// with `pending` (empty for none). Never sent.
    worlds: VecDeque<SmallVec<[u8; 128]>>,
    redundancy: usize,
    /// `(number, server tick)` of the latest acknowledgement.
    acked: Option<(u32, u32)>,
    /// The latest command when last looked at for resending, and since when it
    /// has waited.
    waiting: Option<(u32, f64)>,
}

impl Default for Commands {
    fn default() -> Self {
        Self {
            latest: 0,
            pending: VecDeque::new(),
            worlds: VecDeque::new(),
            redundancy: DEFAULT_REDUNDANCY,
            acked: None,
            waiting: None,
        }
    }
}

impl Commands {
    /// Forget the commands up to `number`: the server's captured values include them.
    pub(super) fn trim_to(&mut self, number: u32) {
        while self.pending.front().is_some_and(|&(pending, _)| pending <= number) {
            self.pending.pop_front();
            self.worlds.pop_front();
        }
    }

    /// How many pending commands the server has not acknowledged yet. Those it has
    /// acknowledged may wait on for the state of their tick (see
    /// [`ClientState::pending_commands`]) but are never sent again.
    fn unacked(&self) -> usize {
        let acked = self.acked.map_or(0, |(number, _)| number);
        self.pending.iter().rev().take_while(|(n, _)| *n > acked).count()
    }

    /// A new connection starts without a backlog.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.worlds.clear();
        self.acked = None;
        self.waiting = None;
    }
}

impl ClientState {
    /// Add the next command and encode the frame to send. Call it once per client
    /// tick, at the server's tick rate: the server processes one a tick. `None`
    /// if the command is longer than [`MAX_COMMAND_BYTES`].
    pub fn command(&mut self, data: &[u8]) -> Option<SmallVec<[u8; 256]>> {
        self.command_with_ctx(data, &[])
    }

    /// [`Self::command`], remembering `ctx` with the command until it is
    /// acknowledged. `ctx` is a client-only sidecar (for a prediction, the frozen
    /// world the input was issued in): it is never sent, and every replay of the
    /// command sees the same bytes. `None` if `ctx` is over [`MAX_WORLD_BYTES`].
    pub fn command_with_ctx(&mut self, data: &[u8], ctx: &[u8]) -> Option<SmallVec<[u8; 256]>> {
        if data.len() > MAX_COMMAND_BYTES || ctx.len() > MAX_WORLD_BYTES {
            return None;
        }
        let commands = &mut self.commands;
        commands.latest = commands.latest.checked_add(1)?;
        if commands.pending.len() >= MAX_PENDING {
            commands.pending.pop_front();
            commands.worlds.pop_front();
        }
        commands
            .pending
            .push_back((commands.latest, SmallVec::from_slice(data)));
        commands.worlds.push_back(SmallVec::from_slice(ctx));
        Some(self.command_frame())
    }

    /// The latest commands again, if they have gone unacknowledged for a while and
    /// no newer one has been sent to repeat them: without this, a lost last
    /// command would never arrive. Call it regularly; [`Self::poll_net`] does.
    pub fn resend_commands(&mut self, now_ms: f64) -> Option<SmallVec<[u8; 256]>> {
        let wait = self
            .clock
            .round_trip_ms()
            .map_or(MIN_RESEND_MS, |rtt| (rtt * 1.25).max(MIN_RESEND_MS));
        let commands = &mut self.commands;
        if commands.unacked() == 0 {
            commands.waiting = None;
            return None;
        }
        match commands.waiting {
            Some((latest, since)) if latest == commands.latest => {
                if now_ms - since < wait {
                    return None;
                }
                commands.waiting = Some((latest, now_ms));
                Some(self.command_frame())
            }
            _ => {
                commands.waiting = Some((commands.latest, now_ms));
                None
            }
        }
    }

    /// A frame with the latest pending commands, of which there is at least one.
    fn command_frame(&mut self) -> SmallVec<[u8; 256]> {
        let commands = &self.commands;
        let count = commands.redundancy.min(commands.unacked());
        let skip = commands.pending.len() - count;
        let first = commands.pending[skip].0;
        let mut body = Vec::new();
        let repeated = commands.pending.range(skip..).map(|(_, data)| &data[..]);
        encode_commands(&mut body, first, repeated);
        let seq = self.next_seq();
        Self::encode_frame(OPCODE_COMMAND, 0, seq, 0, &body)
    }

    /// How many commands each frame carries: the new one and those before it that
    /// are not acknowledged (6, at most [`MAX_COMMANDS_PER_FRAME`]).
    pub fn set_command_redundancy(&mut self, count: usize) {
        self.commands.redundancy = count.clamp(1, MAX_COMMANDS_PER_FRAME);
    }

    /// The number of the latest command; `0` before the first.
    pub fn last_command(&self) -> u32 {
        self.commands.latest
    }

    /// `(number, server tick)`: the state of that tick reflects every command up
    /// to that number.
    pub fn command_ack(&self) -> Option<(u32, u32)> {
        self.commands.acked
    }

    /// Commands the server's captured values (see [`Self::prediction_server`]) do
    /// not include yet, oldest first: what a prediction replays on top of them.
    /// Those are the unacknowledged ones, and the acknowledged ones whose tick's
    /// state has not arrived (see [`Self::acknowledge_commands`]).
    pub fn pending_commands(&self) -> impl ExactSizeIterator<Item = (u32, &[u8])> {
        self.commands
            .pending
            .iter()
            .map(|(number, data)| (*number, &data[..]))
    }

    /// [`Self::pending_commands`] with each command's `ctx` (see
    /// [`Self::command_with_ctx`]).
    pub fn pending_commands_ctx(
        &self,
    ) -> impl ExactSizeIterator<Item = (u32, &[u8], &[u8])> {
        self.commands
            .pending
            .iter()
            .zip(self.commands.worlds.iter())
            .map(|((number, data), ctx)| (*number, &data[..], &ctx[..]))
    }

    /// The server processed commands up to `number` in `tick`. The state of that
    /// tick answers them, and it travels unreliably, so it may be late, lost, or
    /// have been overtaken: a prediction takes it only once exactly that tick's
    /// state is in (see `reconcile`). Until then the commands stay to be replayed.
    pub(super) fn acknowledge_commands(&mut self, number: u32, tick: u32) {
        // Acknowledgements of commands never sent are nonsense; older ones stale.
        let stale = self.commands.acked.is_some_and(|(last, _)| number < last);
        if stale || number > self.commands.latest {
            return;
        }
        self.commands.acked = Some((number, tick));
        if self.matches_ticks() {
            self.ticks.ack(number, tick, self.local_ms);
            self.reconcile_acks();
        } else {
            // Nothing predicts, or the state carries no ticks: the state at hand is
            // the answer.
            self.commands.trim_to(number);
            self.capture_server_values();
        }
        let mut rejected = Vec::new();
        self.predicted_events.on_ack(number, &mut rejected);
        for (channel_id, key) in rejected {
            self.push_event(ClientEvent::PredictedEventRejected { channel_id, key });
        }
        self.push_event(ClientEvent::CommandAck { number, tick });
    }
}
