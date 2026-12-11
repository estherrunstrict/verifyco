//! Couple rooms: two partners submit, and the room opens only when both have, at the same
//! verification level.

pub mod compute;
pub mod repo;
pub mod seal;
pub mod state;

pub use compute::{Compute, ComputeError, Computed, EngineCompute, InputError, PartnerInput};
pub use repo::{Invite, RoomError, RoomId, RoomStore, RoomView, SubmitOutcome};
pub use seal::{ParticipantToken, RoomKey};
pub use state::{Partner, RoomStatus, VerificationLevel};
