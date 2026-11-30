//! Central room lifecycle, hibernation, managed thread supervisor, and tick telemetry.

pub mod error;
pub mod rooms;
pub mod telemetry;
pub mod threads;

pub use error::ManagerError;
pub use rooms::{
    MAX_ROOM_NAME_LEN, RoomEvent, RoomEventListener, RoomId, RoomListingMeta, RoomMeta,
    RoomRegistry, RoomSummary, SeatTicket, is_valid_room_name, random_room_id,
};
pub use telemetry::{TelemetrySummary, TickTelemetry};
pub use threads::{ThreadState, ThreadSupervisor};

#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod tests;
