//! Events and their queue.

use super::ClientState;

/// Undrained events kept before the oldest is discarded.
pub const MAX_EVENTS: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    SchemaReady,
    StateUpdated,
    EntityRemoved(i32),
    /// The join snapshot is complete.
    SyncEnd,
    Joined {
        player_id: i32,
    },
    /// Reply to a ping, echoing its nonce.
    Pong {
        nonce: u32,
    },
    Message {
        kind: String,
        payload: Vec<u8>,
    },
    Timed {
        server_ms: u32,
        input_seq: u32,
        payload: Vec<u8>,
    },
    Voice {
        speaker: String,
        gain: f32,
        payload: Vec<u8>,
    },
    /// The connection was lost; reconnection attempts follow. This and the
    /// events below come from the native transport.
    Dropped {
        code: u32,
    },
    /// The seat is confirmed again.
    Reconnected,
    /// A join or reconnection attempt failed; `code` is `0` if it timed out.
    AttemptFailed {
        code: u32,
    },
    /// The room refused the join with a structured error code and message.
    AuthError {
        code: i32,
        message: String,
    },
    /// The room is over, or the server dropped the connection.
    Left {
        code: u32,
    },
    /// The state of server tick `tick` reflects commands up to `number`.
    CommandAck {
        number: u32,
        tick: u32,
    },
    /// An optimistic local spawn was matched with an authoritative server entity.
    SpawnConfirmed {
        local_id: u32,
        server_entity_id: i32,
    },
    /// An optimistic local spawn expired without server confirmation (mispredict).
    SpawnRejected {
        local_id: u32,
    },
    /// A correlated authoritative entity was removed by the server.
    SpawnRemoved {
        local_id: u32,
        server_entity_id: i32,
    },
    /// An optimistic predicted event was confirmed by the server.
    PredictedEventConfirmed {
        channel_id: u32,
        key: u64,
    },
    /// An optimistic predicted event expired or was rejected (caller should roll back).
    PredictedEventRejected {
        channel_id: u32,
        key: u64,
    },
}

impl ClientState {
    pub(super) fn push_event(&mut self, ev: ClientEvent) {
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
            self.dropped_events += 1;
        }
        self.events.push_back(ev);
    }

    /// Events discarded because the caller did not drain them in time.
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events
    }

    pub fn pop_event(&mut self) -> Option<ClientEvent> {
        self.events.pop_front()
    }

    /// The next event without removing it.
    pub fn peek_event(&self) -> Option<&ClientEvent> {
        self.events.front()
    }

    pub fn pending_events(&self) -> usize {
        self.events.len()
    }
}
