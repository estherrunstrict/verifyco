//! Rooms in Postgres. Every state change runs in one transaction that holds the room's row lock,
//! so sealed inputs, private notices, and reports stay consistent across concurrency and crashes.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use enclave::{ReportOutcome, ReportPayload, ReportToken, UnixSeconds};
use engine::{CheckKind, PrivateResult, SharedReport};
use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use super::compute::{
    COMBINE_TIMEOUT, CheckContext, Compute, ComputeError, Computed, DispatchCompute, InputError,
    Outcome, Submission,
};
use super::seal::{self, OpenError, ParticipantToken, RoomKey, Sealed};
use super::state::{
    BaseLevel, CombineDecision, Effect, EventKind, HoldState, Partner, PartnerHold, ROOM_TTL,
    RecordedEvent, Room, RoomEvent, RoomPhase, RoomStatus, Transition, TransitionError,
    VerificationLevel, is_expirable, is_overdue, submit_event, transition,
};
use crate::enclave::EnclaveClient;

pub const MAX_REFRESHES_PER_DAY: i64 = 10;
pub const MAX_AUTH_SESSIONS_PER_PARTNER: i64 = 3;
const REFRESH_WINDOW: time::Duration = time::Duration::hours(24);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailReason {
    Cancelled,
    Timeout,
    ProviderError,
    SessionExpired,
}

impl AuthFailReason {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthFailReason::Cancelled => "cancelled",
            AuthFailReason::Timeout => "timeout",
            AuthFailReason::ProviderError => "provider_error",
            AuthFailReason::SessionExpired => "session_expired",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "cancelled" => Some(AuthFailReason::Cancelled),
            "timeout" | "timed_out" => Some(AuthFailReason::Timeout),
            "provider_error" => Some(AuthFailReason::ProviderError),
            "session_expired" => Some(AuthFailReason::SessionExpired),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoomId(pub Uuid);

/// What the room's creator hands out. The key travels only in the invite link's fragment.
#[derive(Debug)]
pub struct Invite {
    pub room_id: RoomId,
    pub key: RoomKey,
    pub token_a: ParticipantToken,
    pub token_b: ParticipantToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubmitOutcome {
    pub from: RoomStatus,
    pub to: RoomStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParticipantSeat {
    pub room_id: RoomId,
    pub partner: Partner,
    pub flagged: bool,
    pub partner_hold: PartnerHold,
    pub view: RoomView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateNotice {
    pub status: RoomStatus,
    pub partner_hold: PartnerHold,
    pub private: PrivateResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedReport {
    pub report_token: ReportToken,
    pub report: SharedReport,
    pub disclosed_checks: Vec<CheckKind>,
    pub issued_at: UnixSeconds,
    pub expires_at: UnixSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportRead {
    Waiting,
    Held,
    SelfTyped(SharedReport),
    Verified(VerifiedReport),
    Expired,
    TokenExpired,
    Swept,
}

#[derive(Debug, thiserror::Error)]
pub enum RoomError {
    #[error("no room has this participant token for this partner")]
    UnknownToken,
    #[error("this is not the room's key")]
    WrongKey,
    #[error("the room expired before this action")]
    Expired,
    #[error("the room's results have passed their retention period")]
    RetentionExpired,
    #[error("the room is not ready for this read")]
    NotReady,
    #[error("the room is already {0}")]
    Closed(RoomStatus),
    #[error("the report refresh limit has been reached")]
    RefreshLimitReached,
    #[error("the stored report token failed verification")]
    InvalidReportToken,
    #[error("rejected: {0}")]
    Rejected(#[from] TransitionError),
    #[error(transparent)]
    Compute(#[from] ComputeError),
    #[error(transparent)]
    Input(#[from] InputError),
    #[error("a stored room row could not be read: {0}")]
    Unreadable(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl From<OpenError> for RoomError {
    fn from(_: OpenError) -> Self {
        RoomError::WrongKey
    }
}

/// What `show` reports about a room. Holds no input, no check outcome, and no result value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomView {
    pub id: RoomId,
    pub status: RoomStatus,
    pub level: VerificationLevel,
    pub sealed_by: BTreeSet<Partner>,
    pub results_stored: i64,
    pub created_at: OffsetDateTime,
    pub paid_at: Option<OffsetDateTime>,
    pub opened_at: Option<OffsetDateTime>,
    pub events: Vec<EventRow>,
}

impl RoomView {
    pub fn ttl_anchor(&self) -> OffsetDateTime {
        self.paid_at.unwrap_or(self.created_at)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub event: EventKind,
    pub from: Option<RoomStatus>,
    pub to: RoomStatus,
    pub at: OffsetDateTime,
}

struct Submitter<'a> {
    partner: Partner,
    key: &'a RoomKey,
    submission: &'a Submission,
}

#[derive(Clone, Copy)]
struct RoomRef<'a> {
    id: RoomId,
    room: &'a Room,
    now: OffsetDateTime,
}

#[derive(Clone)]
pub struct RoomStore {
    pool: PgPool,
    compute: Arc<dyn Compute>,
    combine_timeout: Duration,
}

impl RoomStore {
    pub fn new(pool: PgPool, compute: Arc<dyn Compute>) -> Self {
        Self {
            pool,
            compute,
            combine_timeout: COMBINE_TIMEOUT,
        }
    }

    pub fn with_enclave(self, enclave: Arc<dyn EnclaveClient>) -> Self {
        Self {
            pool: self.pool,
            compute: Arc::new(DispatchCompute::new(self.compute, Some(enclave))),
            combine_timeout: self.combine_timeout,
        }
    }

    pub fn with_combine_timeout(mut self, timeout: Duration) -> Self {
        self.combine_timeout = timeout;
        self
    }

    pub fn supports_verified(&self) -> bool {
        self.compute.verifying_key().is_some()
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Creates a room that asks `level` of both partners. The key is generated here and returned,
    /// never stored. Verified rooms start in `PENDING_PAYMENT`.
    pub async fn create(&self, level: &VerificationLevel) -> Result<Invite, RoomError> {
        let invite = Invite {
            room_id: RoomId(Uuid::new_v4()),
            key: RoomKey::generate(),
            token_a: ParticipantToken::generate(),
            token_b: ParticipantToken::generate(),
        };
        let initial_status = match level.base {
            BaseLevel::SelfTyped => RoomStatus::Created,
            BaseLevel::Verified => RoomStatus::PendingPayment,
        };
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO rooms (id, status, base_level, checks, modules, key_check)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(invite.room_id.0)
        .bind(initial_status.as_str())
        .bind(level.base.as_str())
        .bind(level.check_names())
        .bind(level.module_names())
        .bind(seal::key_check(
            &invite.key,
            &key_check_data(invite.room_id),
        ))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO participants (room_id, partner, token_hash) VALUES ($1, 'a', $2), ($1, 'b', $3)",
        )
        .bind(invite.room_id.0)
        .bind(invite.token_a.hash().as_bytes())
        .bind(invite.token_b.hash().as_bytes())
        .execute(&mut *tx)
        .await?;
        record_event(
            &mut tx,
            invite.room_id,
            EventKind::RoomCreated,
            None,
            initial_status,
            OffsetDateTime::now_utc(),
        )
        .await?;
        tx.commit().await?;
        tracing::debug!(room = %invite.room_id.0, level = %level, status = %initial_status, "room created");
        Ok(invite)
    }

    pub async fn seat(
        &self,
        token: &ParticipantToken,
    ) -> Result<Option<ParticipantSeat>, RoomError> {
        let row: Option<SeatRow> = sqlx::query_as(
            "SELECT p.room_id, p.partner, r.hold_state,
                    r.status, r.base_level, r.checks, r.modules, r.created_at, r.paid_at, r.opened_at,
                    (SELECT count(*) FROM participants p2
                     WHERE p2.room_id = r.id
                       AND (p2.private_result IS NOT NULL OR p2.sealed_private IS NOT NULL))
                        + (r.shared_report IS NOT NULL OR r.report_token IS NOT NULL)::int
                        AS results_stored,
                    COALESCE(ARRAY(SELECT partner FROM sealed_inputs WHERE room_id = r.id), ARRAY[]::text[])
                        AS sealed_partners
             FROM participants p
             JOIN rooms r ON r.id = p.room_id
             WHERE p.token_hash = $1",
        )
        .bind(token.hash().as_bytes())
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let (room_id, partner, raw_hold, show_row) = row.into_parts();
        let partner: Partner = decode(&partner)?;
        let hold_state: Option<HoldState> = raw_hold.as_deref().map(decode).transpose()?;
        let partner_hold = hold_state.map_or(PartnerHold::Clear, |h| h.for_partner(partner));
        let flagged = hold_state.is_some_and(|h| h.is_flagged(partner));
        let view = self.build_room_view(room_id, show_row).await?;
        Ok(Some(ParticipantSeat {
            room_id,
            partner,
            flagged,
            partner_hold,
            view,
        }))
    }

    /// Initial partner submit (`Created` or `WaitingForPartner`). Rejects `Held`, `Opened`, and
    /// `Expired` with `Closed`, guaranteeing two concurrent second submits combine at most once.
    pub async fn submit(
        &self,
        room_id: RoomId,
        partner: Partner,
        token: &ParticipantToken,
        key: &RoomKey,
        submission: &Submission,
    ) -> Result<SubmitOutcome, RoomError> {
        let now = OffsetDateTime::now_utc();
        let mut tx = self.pool.begin().await?;

        verify_participant(&mut tx, room_id, partner, token).await?;
        let (room, created_at, key_check) = lock_room(&mut tx, room_id).await?;
        seal::verify_key_check(key, &key_check_data(room_id), &key_check)?;
        if is_expirable(room.status()) && is_overdue(created_at, now) {
            self.apply_direct(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &RoomEvent::TtlExpired,
            )
            .await?;
            tx.commit().await?;
            return Err(RoomError::Expired);
        }
        if matches!(
            room.status(),
            RoomStatus::Held | RoomStatus::Opened | RoomStatus::Expired
        ) {
            return Err(RoomError::Closed(room.status()));
        }
        if room.status() == RoomStatus::PendingPayment {
            return Err(RoomError::Rejected(TransitionError::NotAllowed {
                from: RoomStatus::PendingPayment,
                event: EventKind::FirstSubmitted,
            }));
        }
        if submission.base_level() != room.level.base {
            return Err(RoomError::Rejected(TransitionError::LevelMismatch {
                room: room.level.clone(),
                submitted: submission.nominal_level(),
            }));
        }

        let ctx = CheckContext {
            room_id,
            partner,
            now,
        };
        let submitted_level = self.compute.check(submission, &ctx)?;
        let event = submit_event(&room, partner, submitted_level);
        let submitter = Submitter {
            partner,
            key,
            submission,
        };
        let outcome = self
            .run_event(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &event,
                Some(submitter),
                key,
            )
            .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Records a flagged partner's disclosure on a `Held` room and re-combines under the room lock.
    pub async fn disclose(
        &self,
        room_id: RoomId,
        partner: Partner,
        token: &ParticipantToken,
        key: &RoomKey,
    ) -> Result<SubmitOutcome, RoomError> {
        let now = OffsetDateTime::now_utc();
        let mut tx = self.pool.begin().await?;

        verify_participant(&mut tx, room_id, partner, token).await?;
        let (room, created_at, key_check) = lock_room(&mut tx, room_id).await?;
        seal::verify_key_check(key, &key_check_data(room_id), &key_check)?;
        if is_expirable(room.status()) && is_overdue(created_at, now) {
            self.apply_direct(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &RoomEvent::TtlExpired,
            )
            .await?;
            tx.commit().await?;
            return Err(RoomError::Expired);
        }
        if room.status() == RoomStatus::Expired {
            return Err(RoomError::Closed(RoomStatus::Expired));
        }

        let event = RoomEvent::Disclosed { by: partner };
        let outcome = self
            .run_event(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &event,
                None,
                key,
            )
            .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Replaces a flagged partner's sealed `PartnerToken` on a `Held` room and re-combines.
    pub async fn reverify(
        &self,
        room_id: RoomId,
        partner: Partner,
        token: &ParticipantToken,
        key: &RoomKey,
        partner_token: &enclave::PartnerToken,
    ) -> Result<SubmitOutcome, RoomError> {
        let now = OffsetDateTime::now_utc();
        let mut tx = self.pool.begin().await?;

        verify_participant(&mut tx, room_id, partner, token).await?;
        let (room, created_at, key_check) = lock_room(&mut tx, room_id).await?;
        seal::verify_key_check(key, &key_check_data(room_id), &key_check)?;
        if is_expirable(room.status()) && is_overdue(created_at, now) {
            self.apply_direct(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &RoomEvent::TtlExpired,
            )
            .await?;
            tx.commit().await?;
            return Err(RoomError::Expired);
        }
        if room.status() == RoomStatus::Expired {
            return Err(RoomError::Closed(RoomStatus::Expired));
        }
        let submission = Submission::Verified(partner_token.clone());
        if room.level.base != BaseLevel::Verified {
            return Err(RoomError::Rejected(TransitionError::LevelMismatch {
                room: room.level.clone(),
                submitted: submission.nominal_level(),
            }));
        }

        let ctx = CheckContext {
            room_id,
            partner,
            now,
        };
        let submitted_level = self.compute.check(&submission, &ctx)?;
        let event = RoomEvent::Reverified {
            by: partner,
            level: submitted_level,
        };
        let submitter = Submitter {
            partner,
            key,
            submission: &submission,
        };
        let outcome = self
            .run_event(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &event,
                Some(submitter),
                key,
            )
            .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Decrypts ONLY this participant's `participants.sealed_private` under `key`.
    pub async fn read_private(
        &self,
        room_id: RoomId,
        partner: Partner,
        token: &ParticipantToken,
        key: &RoomKey,
        now: OffsetDateTime,
    ) -> Result<PrivateNotice, RoomError> {
        let row: Option<PrivateReadRow> = sqlx::query_as(
            "SELECT r.status, r.base_level, r.checks, r.modules, r.hold_state,
                    r.created_at, r.paid_at, r.key_check, p.sealed_private
             FROM participants p
             JOIN rooms r ON r.id = p.room_id
             WHERE p.token_hash = $1 AND p.room_id = $2 AND p.partner = $3",
        )
        .bind(token.hash().as_bytes())
        .bind(room_id.0)
        .bind(partner.as_str())
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Err(RoomError::UnknownToken);
        };
        seal::verify_key_check(key, &key_check_data(room_id), &row.key_check)?;
        let status: RoomStatus = decode(&row.status)?;
        let level = VerificationLevel::from_parts(&row.base_level, &row.checks, &row.modules)
            .map_err(RoomError::Unreadable)?;
        if level.base != BaseLevel::Verified {
            return Err(RoomError::Rejected(TransitionError::NotAllowed {
                from: status,
                event: EventKind::HoldRequired,
            }));
        }
        let ttl_anchor = row.paid_at.unwrap_or(row.created_at);
        if status == RoomStatus::Expired || (is_expirable(status) && is_overdue(ttl_anchor, now)) {
            if status != RoomStatus::Expired {
                let _ = self.expire_room(room_id, now).await?;
            }
            return Err(RoomError::Expired);
        }
        if matches!(
            status,
            RoomStatus::PendingPayment | RoomStatus::Created | RoomStatus::WaitingForPartner
        ) {
            return Err(RoomError::NotReady);
        }
        let Some(packed) = row.sealed_private else {
            return if status == RoomStatus::Opened {
                Err(RoomError::RetentionExpired)
            } else {
                Err(RoomError::Unreadable(
                    "held verified room is missing sealed_private".into(),
                ))
            };
        };
        let hold_state: Option<HoldState> = row.hold_state.as_deref().map(decode).transpose()?;
        let partner_hold = hold_state.map_or(PartnerHold::Clear, |h| h.for_partner(partner));
        let plaintext = seal::open_packed(
            key,
            &private_associated_data(room_id, partner, &level),
            &packed,
        )?;
        let private: PrivateResult = serde_json::from_slice(&plaintext)
            .map_err(|_| RoomError::Unreadable("sealed_private could not be parsed".into()))?;
        Ok(PrivateNotice {
            status,
            partner_hold,
            private,
        })
    }

    /// Reads the shared report for `room_id`. For verified rooms, verifies the stored
    /// `ReportToken` signature, `room_id`, level, and expiry before serving.
    pub async fn read_report(
        &self,
        room_id: RoomId,
        now: OffsetDateTime,
    ) -> Result<ReportRead, RoomError> {
        let row: Option<ReportReadRow> = sqlx::query_as(
            "SELECT status, base_level, checks, modules, shared_report, report_token, created_at, paid_at
             FROM rooms WHERE id = $1",
        )
        .bind(room_id.0)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Err(RoomError::UnknownToken);
        };
        let status: RoomStatus = decode(&row.status)?;
        let level = VerificationLevel::from_parts(&row.base_level, &row.checks, &row.modules)
            .map_err(RoomError::Unreadable)?;
        let ttl_anchor = row.paid_at.unwrap_or(row.created_at);
        if status == RoomStatus::Expired || (is_expirable(status) && is_overdue(ttl_anchor, now)) {
            if status != RoomStatus::Expired {
                let _ = self.expire_room(room_id, now).await?;
            }
            return Ok(ReportRead::Expired);
        }
        match status {
            RoomStatus::PendingPayment | RoomStatus::Created | RoomStatus::WaitingForPartner => {
                Ok(ReportRead::Waiting)
            }
            RoomStatus::Held => Ok(ReportRead::Held),
            RoomStatus::Expired => Ok(ReportRead::Expired),
            RoomStatus::Opened => match level.base {
                BaseLevel::SelfTyped => match row.shared_report {
                    Some(sqlx::types::Json(shared)) => Ok(ReportRead::SelfTyped(shared)),
                    None => Ok(ReportRead::Swept),
                },
                BaseLevel::Verified => {
                    let Some(raw) = row.report_token else {
                        return Ok(ReportRead::Swept);
                    };
                    let pinned = self
                        .compute
                        .verifying_key()
                        .ok_or(ComputeError::EnclaveUnavailable)?;
                    let token = ReportToken::from_wire(raw);
                    let payload = verify_stored_report_payload(room_id, &level, &token, pinned)?;
                    if UnixSeconds(now.unix_timestamp()) >= payload.expires_at {
                        return Ok(ReportRead::TokenExpired);
                    }
                    Ok(ReportRead::Verified(verified_from_payload(
                        room_id, &level, token, payload,
                    )?))
                }
            },
        }
    }

    /// Refreshes an opened verified room's `ReportToken` under the room's row lock.
    /// Enforces <= 10 refreshes per rolling 24h window and refuses swept or tampered tokens.
    pub async fn refresh_report(
        &self,
        room_id: RoomId,
        now: OffsetDateTime,
    ) -> Result<VerifiedReport, RoomError> {
        let mut tx = self.pool.begin().await?;
        let (room, _, _, report_token) = lock_room_with_report(&mut tx, room_id).await?;
        let Transition::Direct { next, effects } = transition(&room, &RoomEvent::ReportRefreshed)?
        else {
            unreachable!("ReportRefreshed is always a direct transition");
        };
        let Some(raw) = report_token else {
            return Err(RoomError::RetentionExpired);
        };
        let pinned = self
            .compute
            .verifying_key()
            .ok_or(ComputeError::EnclaveUnavailable)?;
        let stored = ReportToken::from_wire(raw);
        let _ = verify_stored_report_payload(room_id, &room.level, &stored, pinned)?;

        let recent: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events
             WHERE room_id = $1 AND event = 'REPORT_REFRESHED' AND created_at > $2",
        )
        .bind(room_id.0)
        .bind(now - REFRESH_WINDOW)
        .fetch_one(&mut *tx)
        .await?;
        if recent >= MAX_REFRESHES_PER_DAY {
            return Err(RoomError::RefreshLimitReached);
        }

        let refreshed = tokio::time::timeout(self.combine_timeout, self.compute.refresh(&stored))
            .await
            .map_err(|_| RoomError::Compute(ComputeError::TimedOut))??;
        let payload = refreshed
            .verify(pinned, UnixSeconds(now.unix_timestamp()))
            .map_err(|_| {
                tracing::error!("report token invalid room={}", room_id.0);
                RoomError::InvalidReportToken
            })?;
        let verified = verified_from_payload(room_id, &room.level, refreshed, payload)?;

        sqlx::query("UPDATE rooms SET report_token = $2, updated_at = $3 WHERE id = $1")
            .bind(room_id.0)
            .bind(verified.report_token.as_str())
            .bind(now)
            .execute(&mut *tx)
            .await?;
        for effect in effects {
            if let Effect::RecordEvent(ev) = effect {
                record_event(&mut tx, room_id, ev.event, Some(ev.from), ev.to, now).await?;
            }
        }
        tx.commit().await?;
        tracing::debug!(
            room = %room_id.0,
            from = %room.status(),
            to = %next.status(),
            "report token refreshed"
        );
        Ok(verified)
    }

    /// Expires every room still `PENDING_PAYMENT`, `CREATED`, `WAITING_FOR_PARTNER`, or `HELD`
    /// `ROOM_TTL` after `coalesce(paid_at, created_at)`, deleting all sealed inputs, clearing
    /// stored notices, and setting `REFUND_DUE` on paid rooms in the same transaction.
    pub async fn expire_due(&self, now: OffsetDateTime) -> Result<u64, RoomError> {
        let mut tx = self.pool.begin().await?;
        let due: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM rooms
             WHERE status IN ('PENDING_PAYMENT', 'CREATED', 'WAITING_FOR_PARTNER', 'HELD')
               AND coalesce(paid_at, created_at) <= $1
             ORDER BY coalesce(paid_at, created_at) FOR UPDATE SKIP LOCKED",
        )
        .bind(now - ROOM_TTL)
        .fetch_all(&mut *tx)
        .await?;
        for id in &due {
            let room_id = RoomId(*id);
            let (room, _, _) = lock_room(&mut tx, room_id).await?;
            apply_direct_in(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &RoomEvent::TtlExpired,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(due.len() as u64)
    }

    /// Expires one room if overdue, waiting on any concurrent transaction holding its row lock.
    pub async fn expire_room(
        &self,
        room_id: RoomId,
        now: OffsetDateTime,
    ) -> Result<bool, RoomError> {
        let mut tx = self.pool.begin().await?;
        let expired = expire_room_in(&mut tx, room_id, now).await?;
        if expired {
            tx.commit().await?;
        }
        Ok(expired)
    }

    /// Clears `shared_report`, `report_token`, `private_result`, and `sealed_private` on `OPENED`
    /// rooms whose `opened_at <= now - retention`.
    pub async fn sweep_retention(
        &self,
        now: OffsetDateTime,
        retention: time::Duration,
    ) -> Result<u64, RoomError> {
        let mut tx = self.pool.begin().await?;
        let due: Vec<Uuid> = sqlx::query_scalar(
            "SELECT r.id FROM rooms r
             WHERE r.status = 'OPENED'
               AND coalesce(r.opened_at, r.updated_at) <= $1
               AND (
                   r.shared_report IS NOT NULL
                   OR r.report_token IS NOT NULL
                   OR EXISTS (
                       SELECT 1 FROM participants p
                       WHERE p.room_id = r.id
                         AND (p.private_result IS NOT NULL OR p.sealed_private IS NOT NULL)
                   )
               )
             ORDER BY coalesce(r.opened_at, r.updated_at)
             FOR UPDATE SKIP LOCKED",
        )
        .bind(now - retention)
        .fetch_all(&mut *tx)
        .await?;
        if due.is_empty() {
            return Ok(0);
        }
        sqlx::query(
            "UPDATE rooms
             SET shared_report = NULL, report_token = NULL, updated_at = $2
             WHERE id = ANY($1)",
        )
        .bind(&due)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE participants
             SET private_result = NULL, sealed_private = NULL
             WHERE room_id = ANY($1)",
        )
        .bind(&due)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(due.len() as u64)
    }

    pub async fn show(&self, room_id: RoomId) -> Result<Option<RoomView>, RoomError> {
        let row: Option<ShowRow> = sqlx::query_as(
            "SELECT r.status, r.base_level, r.checks, r.modules, r.created_at, r.paid_at, r.opened_at,
                (SELECT count(*) FROM participants p
                 WHERE p.room_id = r.id
                   AND (p.private_result IS NOT NULL OR p.sealed_private IS NOT NULL))
                    + (r.shared_report IS NOT NULL OR r.report_token IS NOT NULL)::int
                    AS results_stored,
                COALESCE(ARRAY(SELECT partner FROM sealed_inputs WHERE room_id = r.id), ARRAY[]::text[])
                    AS sealed_partners
             FROM rooms r WHERE r.id = $1",
        )
        .bind(room_id.0)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(self.build_room_view(room_id, row).await?))
    }

    async fn build_room_view(&self, room_id: RoomId, row: ShowRow) -> Result<RoomView, RoomError> {
        let ShowRow {
            status,
            base_level: base,
            checks,
            modules,
            created_at,
            paid_at,
            opened_at,
            results_stored,
            sealed_partners,
        } = row;
        let sealed_by: BTreeSet<Partner> = sealed_partners
            .iter()
            .map(|p| decode(p))
            .collect::<Result<_, _>>()?;
        let events: Vec<(String, Option<String>, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT event, from_status, to_status, created_at FROM room_events
             WHERE room_id = $1
               AND event NOT IN ('AUTH_STARTED', 'AUTH_FAILED')
             ORDER BY id",
        )
        .bind(room_id.0)
        .fetch_all(&self.pool)
        .await?;
        Ok(RoomView {
            id: room_id,
            status: decode(&status)?,
            level: VerificationLevel::from_parts(&base, &checks, &modules)
                .map_err(RoomError::Unreadable)?,
            sealed_by,
            results_stored,
            created_at,
            paid_at,
            opened_at,
            events: events
                .into_iter()
                .map(|(event, from, to, at)| {
                    Ok(EventRow {
                        event: decode(&event)?,
                        from: from.as_deref().map(decode).transpose()?,
                        to: decode(&to)?,
                        at,
                    })
                })
                .collect::<Result<_, RoomError>>()?,
        })
    }

    pub async fn auth_attempts(&self, room_id: RoomId, partner: Partner) -> Result<i64, RoomError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events
             WHERE room_id = $1 AND event = 'AUTH_STARTED' AND partner = $2",
        )
        .bind(room_id.0)
        .bind(partner.as_str())
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }

    /// Atomically checks the 3-session cap under the room's row lock and records `AUTH_STARTED`.
    /// Returns `Ok(None)` when the partner already reached `MAX_AUTH_SESSIONS_PER_PARTNER`.
    pub async fn record_auth_started(
        &self,
        room_id: RoomId,
        partner: Partner,
        now: OffsetDateTime,
    ) -> Result<Option<i64>, RoomError> {
        let mut tx = self.pool.begin().await?;
        let (room, ttl_anchor, _) = lock_room(&mut tx, room_id).await?;
        if room.level.base != BaseLevel::Verified {
            return Err(RoomError::NotReady);
        }
        if is_expirable(room.status()) && is_overdue(ttl_anchor, now) {
            apply_direct_in(
                &mut tx,
                RoomRef {
                    id: room_id,
                    room: &room,
                    now,
                },
                &RoomEvent::TtlExpired,
            )
            .await?;
            tx.commit().await?;
            return Err(RoomError::Expired);
        }
        if !can_partner_auth(&room.phase, partner) {
            return Err(RoomError::Closed(room.status()));
        }
        let started: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events
             WHERE room_id = $1 AND event = 'AUTH_STARTED' AND partner = $2",
        )
        .bind(room_id.0)
        .bind(partner.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if started >= MAX_AUTH_SESSIONS_PER_PARTNER {
            return Ok(None);
        }
        let status = room.status().as_str();
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, partner, created_at)
             VALUES ($1, 'AUTH_STARTED', $2, $2, $3, $4)",
        )
        .bind(room_id.0)
        .bind(status)
        .bind(partner.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(started + 1))
    }

    /// Records `AUTH_FAILED` idempotently (at most once per `AUTH_STARTED`) and returns total
    /// `AUTH_STARTED` count for `(room_id, partner)`.
    pub async fn record_auth_failed(
        &self,
        room_id: RoomId,
        partner: Partner,
        reason: AuthFailReason,
        now: OffsetDateTime,
    ) -> Result<i64, RoomError> {
        let mut tx = self.pool.begin().await?;
        let (room, ttl_anchor, _) = lock_room(&mut tx, room_id).await?;
        let started: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events
             WHERE room_id = $1 AND event = 'AUTH_STARTED' AND partner = $2",
        )
        .bind(room_id.0)
        .bind(partner.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if room.level.base != BaseLevel::Verified
            || (is_expirable(room.status()) && is_overdue(ttl_anchor, now))
            || !can_partner_auth(&room.phase, partner)
        {
            return Ok(started);
        }
        let failed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events
             WHERE room_id = $1 AND event = 'AUTH_FAILED' AND partner = $2",
        )
        .bind(room_id.0)
        .bind(partner.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if failed < started {
            let status = room.status().as_str();
            sqlx::query(
                "INSERT INTO room_events (room_id, event, from_status, to_status, partner, reason, created_at)
                 VALUES ($1, 'AUTH_FAILED', $2, $2, $3, $4, $5)",
            )
            .bind(room_id.0)
            .bind(status)
            .bind(partner.as_str())
            .bind(reason.as_str())
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
        Ok(started)
    }

    async fn apply_direct(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        target: RoomRef<'_>,
        event: &RoomEvent,
    ) -> Result<SubmitOutcome, RoomError> {
        apply_direct_in(tx, target, event).await
    }

    async fn run_event(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        target: RoomRef<'_>,
        event: &RoomEvent,
        submitter: Option<Submitter<'_>>,
        key: &RoomKey,
    ) -> Result<SubmitOutcome, RoomError> {
        let RoomRef {
            id: room_id, room, ..
        } = target;
        match transition(room, event)? {
            Transition::Direct { next, effects } => {
                self.apply_effects_and_update(tx, target, &next, &effects, submitter, None)
                    .await
            }
            Transition::NeedsCombine(pending) => {
                if pending.seals_input_before_combine() {
                    let s = submitter.as_ref().ok_or_else(|| {
                        RoomError::Unreadable("seal before combine ran without a submitter".into())
                    })?;
                    let sealed = seal::seal(
                        s.key,
                        &associated_data(room_id, s.partner, &room.level),
                        &s.submission.to_seal_bytes(),
                    );
                    store_sealed(tx, room_id, s.partner, &sealed).await?;
                }

                let (sub_a, sub_b) = match submitter.as_ref() {
                    Some(s) => {
                        let other_partner = s.partner.other();
                        let other_sealed = load_sealed(tx, room_id, other_partner).await?;
                        let other_bytes = seal::open(
                            key,
                            &associated_data(room_id, other_partner, &room.level),
                            &other_sealed,
                        )?;
                        let other = Submission::from_sealed_bytes(&room.level, &other_bytes)
                            .map_err(RoomError::Unreadable)?;
                        match s.partner {
                            Partner::A => (s.submission.clone(), other),
                            Partner::B => (other, s.submission.clone()),
                        }
                    }
                    None => {
                        let sealed_a = load_sealed(tx, room_id, Partner::A).await?;
                        let sealed_b = load_sealed(tx, room_id, Partner::B).await?;
                        let bytes_a = seal::open(
                            key,
                            &associated_data(room_id, Partner::A, &room.level),
                            &sealed_a,
                        )?;
                        let bytes_b = seal::open(
                            key,
                            &associated_data(room_id, Partner::B, &room.level),
                            &sealed_b,
                        )?;
                        let sub_a = Submission::from_sealed_bytes(&room.level, &bytes_a)
                            .map_err(RoomError::Unreadable)?;
                        let sub_b = Submission::from_sealed_bytes(&room.level, &bytes_b)
                            .map_err(RoomError::Unreadable)?;
                        (sub_a, sub_b)
                    }
                };

                let outcome = tokio::time::timeout(
                    self.combine_timeout,
                    self.compute.compute(&sub_a, &sub_b, pending.disclosures()),
                )
                .await
                .map_err(|_| RoomError::Compute(ComputeError::TimedOut))??;

                let decision = match &outcome {
                    Outcome::Open(_) => CombineDecision::Open,
                    Outcome::Held { flagged, .. } => CombineDecision::Held {
                        flagged: flagged.clone(),
                    },
                };
                let (next, effects) = pending.resolve(decision)?;
                let submit_outcome = self
                    .apply_effects_and_update(
                        tx,
                        target,
                        &next,
                        &effects,
                        submitter,
                        Some((&outcome, key)),
                    )
                    .await?;
                if let Outcome::Held {
                    flagged, disclosed, ..
                } = &outcome
                {
                    let mut current_phase = next;
                    for &partner in disclosed {
                        let RoomPhase::Held(hold) = current_phase else {
                            break;
                        };
                        if hold.for_partner(partner) != PartnerHold::Flagged {
                            continue;
                        }
                        let current_room = Room {
                            level: room.level.clone(),
                            phase: current_phase,
                        };
                        let Transition::NeedsCombine(disclose_pending) =
                            transition(&current_room, &RoomEvent::Disclosed { by: partner })?
                        else {
                            return Err(RoomError::Unreadable(
                                "enclave disclosure propagation did not yield pending combine"
                                    .into(),
                            ));
                        };
                        let (after_phase, after_effects) =
                            disclose_pending.resolve(CombineDecision::Held {
                                flagged: flagged.clone(),
                            })?;
                        self.apply_effects_and_update(
                            tx,
                            RoomRef {
                                id: room_id,
                                room: &current_room,
                                now: target.now,
                            },
                            &after_phase,
                            &after_effects,
                            None,
                            Some((&outcome, key)),
                        )
                        .await?;
                        current_phase = after_phase;
                    }
                }
                Ok(submit_outcome)
            }
        }
    }

    async fn apply_effects_and_update(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        target: RoomRef<'_>,
        next: &RoomPhase,
        effects: &[Effect],
        submitter: Option<Submitter<'_>>,
        combine_result: Option<(&Outcome, &RoomKey)>,
    ) -> Result<SubmitOutcome, RoomError> {
        apply_effects_and_update_in(tx, target, next, effects, submitter, combine_result).await
    }
}

pub async fn confirm_room_payment_in(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    now: OffsetDateTime,
) -> Result<SubmitOutcome, RoomError> {
    let (room, _, _) = lock_room(tx, room_id).await?;
    apply_direct_in(
        tx,
        RoomRef {
            id: room_id,
            room: &room,
            now,
        },
        &RoomEvent::PaymentConfirmed,
    )
    .await
}

pub async fn expire_room_in(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    now: OffsetDateTime,
) -> Result<bool, RoomError> {
    let (room, ttl_anchor, _) = lock_room(tx, room_id).await?;
    if !is_expirable(room.status()) || !is_overdue(ttl_anchor, now) {
        return Ok(false);
    }
    apply_direct_in(
        tx,
        RoomRef {
            id: room_id,
            room: &room,
            now,
        },
        &RoomEvent::TtlExpired,
    )
    .await?;
    Ok(true)
}

pub async fn record_expired_refund_event_once_in(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let paid_expired: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM rooms
            WHERE id = $1 AND status = 'EXPIRED' AND paid_at IS NOT NULL
         )",
    )
    .bind(room_id.0)
    .fetch_one(&mut **tx)
    .await?;
    if !paid_expired {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO room_events (room_id, event, from_status, to_status, created_at)
         VALUES ($1, 'REFUNDED', 'EXPIRED', 'EXPIRED', $2)
         ON CONFLICT (room_id, event) WHERE event IN ('PAYMENT_CONFIRMED', 'REFUNDED') DO NOTHING",
    )
    .bind(room_id.0)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn apply_direct_in(
    tx: &mut Transaction<'_, Postgres>,
    target: RoomRef<'_>,
    event: &RoomEvent,
) -> Result<SubmitOutcome, RoomError> {
    let Transition::Direct { next, effects } = transition(target.room, event)? else {
        return Err(RoomError::Unreadable(
            "direct transition unexpectedly required combine".into(),
        ));
    };
    apply_effects_and_update_in(tx, target, &next, &effects, None, None).await
}

async fn apply_effects_and_update_in(
    tx: &mut Transaction<'_, Postgres>,
    target: RoomRef<'_>,
    next: &RoomPhase,
    effects: &[Effect],
    submitter: Option<Submitter<'_>>,
    combine_result: Option<(&Outcome, &RoomKey)>,
) -> Result<SubmitOutcome, RoomError> {
    let RoomRef {
        id: room_id,
        room,
        now,
    } = target;
    let missing = || RoomError::Unreadable("a room effect ran without required data".into());
    let mut shared_report: Option<SharedReport> = None;
    let mut report_token: Option<String> = None;
    let mut opened_at: Option<OffsetDateTime> = None;
    let mut paid_at: Option<OffsetDateTime> = None;

    for effect in effects {
        match *effect {
            Effect::SetPaidAt => {
                paid_at = Some(now);
            }
            Effect::SealInput => {
                let s = submitter.as_ref().ok_or_else(missing)?;
                let sealed = seal::seal(
                    s.key,
                    &associated_data(room_id, s.partner, &room.level),
                    &s.submission.to_seal_bytes(),
                );
                store_sealed(tx, room_id, s.partner, &sealed).await?;
            }
            Effect::StoreOpenResults => {
                let (outcome, key) = combine_result.ok_or_else(missing)?;
                let Outcome::Open(computed) = outcome else {
                    return Err(missing());
                };
                opened_at = Some(now);
                match computed {
                    Computed::SelfTyped {
                        private_a,
                        private_b,
                        shared,
                    } => {
                        store_plaintext_private_results(tx, room_id, private_a, private_b).await?;
                        shared_report = Some((**shared).clone());
                    }
                    Computed::Verified {
                        private_a,
                        private_b,
                        report_token: token,
                    } => {
                        store_sealed_private_results(
                            tx,
                            room_id,
                            &room.level,
                            key,
                            private_a,
                            private_b,
                        )
                        .await?;
                        report_token = Some(token.as_str().to_owned());
                    }
                }
            }
            Effect::StoreHoldNotices => {
                let (outcome, key) = combine_result.ok_or_else(missing)?;
                let Outcome::Held {
                    private_a,
                    private_b,
                    ..
                } = outcome
                else {
                    return Err(missing());
                };
                store_sealed_private_results(tx, room_id, &room.level, key, private_a, private_b)
                    .await?;
            }
            Effect::DeleteSealedInputs => {
                sqlx::query("DELETE FROM sealed_inputs WHERE room_id = $1")
                    .bind(room_id.0)
                    .execute(&mut **tx)
                    .await?;
            }
            Effect::ClearNotices => {
                sqlx::query(
                    "UPDATE participants
                     SET private_result = NULL, sealed_private = NULL
                     WHERE room_id = $1",
                )
                .bind(room_id.0)
                .execute(&mut **tx)
                .await?;
            }
            Effect::MarkRefundDue => {
                sqlx::query(
                    "UPDATE payments
                     SET status = 'REFUND_DUE', updated_at = $2
                     WHERE room_id = $1 AND status = 'CONFIRMED'",
                )
                .bind(room_id.0)
                .bind(now)
                .execute(&mut **tx)
                .await?;
            }
            Effect::RecordEvent(RecordedEvent { event, from, to }) => {
                record_event(tx, room_id, event, Some(from), to, now).await?;
            }
        }
    }

    if !effects.is_empty() || next != &room.phase {
        sqlx::query(
            "UPDATE rooms
             SET status = $2,
                 hold_state = $3,
                 shared_report = coalesce($4, shared_report),
                 report_token = coalesce($5, report_token),
                 opened_at = coalesce($6, opened_at),
                 paid_at = coalesce($7, paid_at),
                 updated_at = $8
             WHERE id = $1",
        )
        .bind(room_id.0)
        .bind(next.status().as_str())
        .bind(next.hold_state().map(HoldState::as_str))
        .bind(shared_report.map(sqlx::types::Json))
        .bind(report_token)
        .bind(opened_at)
        .bind(paid_at)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    }

    tracing::debug!(
        room = %room_id.0,
        from = %room.status(),
        to = %next.status(),
        "room transition"
    );
    Ok(SubmitOutcome {
        from: room.status(),
        to: next.status(),
    })
}

#[derive(sqlx::FromRow)]
struct SeatRow {
    room_id: Uuid,
    partner: String,
    hold_state: Option<String>,
    status: String,
    base_level: String,
    checks: Vec<String>,
    modules: Vec<String>,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
    opened_at: Option<OffsetDateTime>,
    results_stored: i64,
    sealed_partners: Vec<String>,
}

impl SeatRow {
    fn into_parts(self) -> (RoomId, String, Option<String>, ShowRow) {
        (
            RoomId(self.room_id),
            self.partner,
            self.hold_state,
            ShowRow {
                status: self.status,
                base_level: self.base_level,
                checks: self.checks,
                modules: self.modules,
                created_at: self.created_at,
                paid_at: self.paid_at,
                opened_at: self.opened_at,
                results_stored: self.results_stored,
                sealed_partners: self.sealed_partners,
            },
        )
    }
}

#[derive(sqlx::FromRow)]
struct ShowRow {
    status: String,
    base_level: String,
    checks: Vec<String>,
    modules: Vec<String>,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
    opened_at: Option<OffsetDateTime>,
    results_stored: i64,
    sealed_partners: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    base_level: String,
    checks: Vec<String>,
    modules: Vec<String>,
    hold_state: Option<String>,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
    key_check: Vec<u8>,
    report_token: Option<String>,
}

#[derive(sqlx::FromRow)]
struct PrivateReadRow {
    status: String,
    base_level: String,
    checks: Vec<String>,
    modules: Vec<String>,
    hold_state: Option<String>,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
    key_check: Vec<u8>,
    sealed_private: Option<Vec<u8>>,
}

#[derive(sqlx::FromRow)]
struct ReportReadRow {
    status: String,
    base_level: String,
    checks: Vec<String>,
    modules: Vec<String>,
    shared_report: Option<sqlx::types::Json<SharedReport>>,
    report_token: Option<String>,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
}

fn verify_stored_report_payload(
    room_id: RoomId,
    level: &VerificationLevel,
    token: &ReportToken,
    pinned: &enclave::PinnedKey,
) -> Result<ReportPayload, RoomError> {
    let payload = token.verify(pinned, UnixSeconds(i64::MIN)).map_err(|_| {
        tracing::error!("report token invalid room={}", room_id.0);
        RoomError::InvalidReportToken
    })?;
    validate_report_payload(room_id, level, &payload)?;
    Ok(payload)
}

fn validate_report_payload(
    room_id: RoomId,
    level: &VerificationLevel,
    payload: &ReportPayload,
) -> Result<(), RoomError> {
    let expected_room = enclave::RoomId::from_bytes(*room_id.0.as_bytes());
    if payload.room_id != expected_room
        || VerificationLevel::from_enclave(&payload.level) != *level
        || payload.is_held()
    {
        tracing::error!("report token invalid room={}", room_id.0);
        return Err(RoomError::InvalidReportToken);
    }
    Ok(())
}

fn verified_from_payload(
    room_id: RoomId,
    level: &VerificationLevel,
    report_token: ReportToken,
    payload: ReportPayload,
) -> Result<VerifiedReport, RoomError> {
    validate_report_payload(room_id, level, &payload)?;
    let ReportOutcome::Open {
        report,
        disclosed_checks,
    } = payload.outcome
    else {
        tracing::error!("report token invalid room={}", room_id.0);
        return Err(RoomError::InvalidReportToken);
    };
    Ok(VerifiedReport {
        report_token,
        report: *report,
        disclosed_checks,
        issued_at: payload.issued_at,
        expires_at: payload.expires_at,
    })
}

fn key_check_data(room_id: RoomId) -> Vec<u8> {
    format!("verifyco-room-key-check-v1:{}", room_id.0).into_bytes()
}

fn associated_data(room_id: RoomId, partner: Partner, level: &VerificationLevel) -> Vec<u8> {
    format!("verifyco-room-v1:{}:{}:{level}", room_id.0, partner).into_bytes()
}

fn private_associated_data(
    room_id: RoomId,
    partner: Partner,
    level: &VerificationLevel,
) -> Vec<u8> {
    format!("verifyco-private-v1:{}:{}:{level}", room_id.0, partner).into_bytes()
}

async fn verify_participant(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    partner: Partner,
    token: &ParticipantToken,
) -> Result<(), RoomError> {
    let owner: Option<(Uuid, String)> =
        sqlx::query_as("SELECT room_id, partner FROM participants WHERE token_hash = $1")
            .bind(token.hash().as_bytes())
            .fetch_optional(&mut **tx)
            .await?;
    if owner != Some((room_id.0, partner.as_str().to_owned())) {
        return Err(RoomError::UnknownToken);
    }
    Ok(())
}

async fn lock_room(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
) -> Result<(Room, OffsetDateTime, Vec<u8>), RoomError> {
    let (room, created_at, key_check, _) = lock_room_with_report(tx, room_id).await?;
    Ok((room, created_at, key_check))
}

async fn lock_room_with_report(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
) -> Result<(Room, OffsetDateTime, Vec<u8>, Option<String>), RoomError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, base_level, checks, modules, hold_state, created_at, paid_at, key_check, report_token
         FROM rooms WHERE id = $1 FOR UPDATE",
    )
    .bind(room_id.0)
    .fetch_optional(&mut **tx)
    .await?;
    let LockedRow {
        status,
        base_level: base,
        checks,
        modules,
        hold_state,
        created_at,
        paid_at,
        key_check,
        report_token,
    } = row.ok_or(RoomError::UnknownToken)?;
    let sealed_rows: Vec<String> =
        sqlx::query_scalar("SELECT partner FROM sealed_inputs WHERE room_id = $1")
            .bind(room_id.0)
            .fetch_all(&mut **tx)
            .await?;
    let status: RoomStatus = decode(&status)?;
    let level =
        VerificationLevel::from_parts(&base, &checks, &modules).map_err(RoomError::Unreadable)?;
    let sealed_by: BTreeSet<Partner> = sealed_rows
        .iter()
        .map(|p| decode(p))
        .collect::<Result<_, _>>()?;
    let hold_state: Option<HoldState> = hold_state.as_deref().map(decode).transpose()?;
    let phase = RoomPhase::from_db(level.base, status, sealed_by, hold_state)
        .map_err(RoomError::Unreadable)?;
    Ok((
        Room { level, phase },
        paid_at.unwrap_or(created_at),
        key_check,
        report_token,
    ))
}

async fn store_sealed(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    partner: Partner,
    sealed: &Sealed,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sealed_inputs (room_id, partner, nonce, ciphertext) VALUES ($1, $2, $3, $4)
         ON CONFLICT (room_id, partner) DO UPDATE
         SET nonce = excluded.nonce, ciphertext = excluded.ciphertext, created_at = now()",
    )
    .bind(room_id.0)
    .bind(partner.as_str())
    .bind(&sealed.nonce[..])
    .bind(&sealed.ciphertext)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn load_sealed(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    partner: Partner,
) -> Result<Sealed, RoomError> {
    let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT nonce, ciphertext FROM sealed_inputs WHERE room_id = $1 AND partner = $2",
    )
    .bind(room_id.0)
    .bind(partner.as_str())
    .fetch_one(&mut **tx)
    .await?;
    Ok(Sealed {
        nonce: nonce
            .try_into()
            .map_err(|_| RoomError::Unreadable("a stored nonce is not 12 bytes".into()))?,
        ciphertext,
    })
}

async fn store_plaintext_private_results(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    private_a: &PrivateResult,
    private_b: &PrivateResult,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE participants SET private_result = CASE partner WHEN 'a' THEN $2 ELSE $3 END
         WHERE room_id = $1",
    )
    .bind(room_id.0)
    .bind(sqlx::types::Json(private_a))
    .bind(sqlx::types::Json(private_b))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn store_sealed_private_results(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    level: &VerificationLevel,
    key: &RoomKey,
    private_a: &PrivateResult,
    private_b: &PrivateResult,
) -> Result<(), RoomError> {
    let bytes_a = serde_json::to_vec(private_a)
        .map_err(|_| RoomError::Unreadable("private result a could not be serialized".into()))?;
    let bytes_b = serde_json::to_vec(private_b)
        .map_err(|_| RoomError::Unreadable("private result b could not be serialized".into()))?;
    let sealed_a = seal::seal_packed(
        key,
        &private_associated_data(room_id, Partner::A, level),
        &bytes_a,
    );
    let sealed_b = seal::seal_packed(
        key,
        &private_associated_data(room_id, Partner::B, level),
        &bytes_b,
    );
    sqlx::query(
        "UPDATE participants SET sealed_private = CASE partner WHEN 'a' THEN $2 ELSE $3 END
         WHERE room_id = $1",
    )
    .bind(room_id.0)
    .bind(sealed_a)
    .bind(sealed_b)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn record_event(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    event: EventKind,
    from: Option<RoomStatus>,
    to: RoomStatus,
    at: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO room_events (room_id, event, from_status, to_status, created_at)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(room_id.0)
    .bind(event.as_str())
    .bind(from.map(RoomStatus::as_str))
    .bind(to.as_str())
    .bind(at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn can_partner_auth(phase: &RoomPhase, partner: Partner) -> bool {
    match phase {
        RoomPhase::Created => partner == Partner::A,
        RoomPhase::WaitingForPartner { sealed_by } => {
            *sealed_by == Partner::A && partner == Partner::B
        }
        RoomPhase::Held(hold) => hold.is_flagged(partner),
        _ => false,
    }
}

fn decode<T: std::str::FromStr<Err = String>>(raw: &str) -> Result<T, RoomError> {
    raw.parse().map_err(RoomError::Unreadable)
}
