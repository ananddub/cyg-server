//! Central room lifecycle, hibernation, managed thread supervisor, and tick telemetry.

pub mod error;
pub mod rooms;
pub mod telemetry;
pub mod threads;

pub use error::ManagerError;
pub use rooms::{RoomEvent, RoomEventListener, RoomId, RoomMeta, RoomRegistry, RoomSummary, SeatTicket};
pub use telemetry::{TelemetrySummary, TickTelemetry};
pub use threads::{ThreadState, ThreadSupervisor};

#[cfg(test)]
mod tests;
