//! Couple rooms: two partners submit, and the room opens only when both have, at the same
//! verification level.

pub mod compute;
pub mod repo;
pub mod seal;
pub mod state;

pub use compute::{
    COMBINE_TIMEOUT, CheckContext, Compute, ComputeError, Computed, DispatchCompute,
    EnclaveCompute, EngineCompute, InputError, MAX_INPUT_BYTES, MAX_TOKEN_BYTES, Outcome,
    PartnerInput, Submission,
};
pub use repo::{
    AuthFailReason, AuthReservation, EventRow, Invite, MAX_AUTH_SESSIONS_PER_PARTNER,
    MAX_REFRESHES_PER_DAY, ParticipantSeat, PrivateNotice, PurgeOutcome, ReportRead, RoomError,
    RoomId, RoomStore, RoomView, SubmitOutcome, VerifiedReport, confirm_room_payment_in,
    expire_room_in, record_expired_refund_event_once_in,
};
pub use seal::{ParticipantToken, RoomKey};
pub use state::{
    BaseLevel, HoldState, Partner, PartnerHold, RoomStatus, VerificationLevel, check_kind_label,
    check_kind_str, parse_check_kind,
};
