//! Rooms in Postgres. Every change runs in one transaction that holds the room's row lock, so the
//! sealed input is deleted in the same transaction that opens or expires the room.

use std::sync::Arc;

use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use super::compute::{Compute, ComputeError, Computed, InputError, PartnerInput};
use super::seal::{self, OpenError, ParticipantToken, RoomKey, Sealed};
use super::state::{
    Effect, EventKind, Partner, ROOM_TTL, Room, RoomEvent, RoomStatus, TransitionError,
    VerificationLevel, is_overdue, submit_event, transition,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoomId(pub Uuid);

/// What the room's creator hands out. The key goes only into the invite link's fragment.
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

#[derive(Debug, thiserror::Error)]
pub enum RoomError {
    #[error("no room has this participant token for this partner")]
    UnknownToken,
    #[error("this is not the room's key")]
    WrongKey,
    #[error("the room expired before this submit")]
    Expired,
    #[error("the room is already {0}")]
    Closed(RoomStatus),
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

/// What `show` reports about a room. It holds no input and no result value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomView {
    pub id: RoomId,
    pub status: RoomStatus,
    pub level: VerificationLevel,
    pub sealed_by: Option<Partner>,
    pub results_stored: i64,
    pub created_at: OffsetDateTime,
    pub events: Vec<EventRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRow {
    pub event: EventKind,
    pub from: Option<RoomStatus>,
    pub to: RoomStatus,
    pub at: OffsetDateTime,
}

/// The submitter's side of a submit, which only `SealInput` and `OpenAndCompute` read.
struct Submitter<'a> {
    partner: Partner,
    key: &'a RoomKey,
    input: &'a PartnerInput,
}

#[derive(Clone)]
pub struct RoomStore {
    pool: PgPool,
    compute: Arc<dyn Compute>,
}

impl RoomStore {
    pub fn new(pool: PgPool, compute: Arc<dyn Compute>) -> Self {
        Self { pool, compute }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Creates a room that asks `level` of both partners. The key is generated here and returned,
    /// never stored.
    pub async fn create(&self, level: &VerificationLevel) -> Result<Invite, RoomError> {
        let invite = Invite {
            room_id: RoomId(Uuid::new_v4()),
            key: RoomKey::generate(),
            token_a: ParticipantToken::generate(),
            token_b: ParticipantToken::generate(),
        };
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO rooms (id, base_level, modules, key_check) VALUES ($1, $2, $3, $4)",
        )
        .bind(invite.room_id.0)
        .bind(level.base.as_str())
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
            RoomStatus::Created,
            OffsetDateTime::now_utc(),
        )
        .await?;
        tx.commit().await?;
        tracing::debug!(room = %invite.room_id.0, level = %level, "room created");
        Ok(invite)
    }

    /// One partner's submit. The first submit seals the input with `key`; the second opens the
    /// first with `key`, computes, stores only the results, and deletes the sealed input. On any
    /// error the transaction rolls back and the room stays as it was, except that a room past its
    /// time is expired first and `RoomError::Expired` is returned.
    pub async fn submit(
        &self,
        room_id: RoomId,
        partner: Partner,
        token: &ParticipantToken,
        key: &RoomKey,
        level: VerificationLevel,
        input: &PartnerInput,
    ) -> Result<SubmitOutcome, RoomError> {
        let now = OffsetDateTime::now_utc();
        let mut tx = self.pool.begin().await?;

        let owner: Option<(Uuid, String)> =
            sqlx::query_as("SELECT room_id, partner FROM participants WHERE token_hash = $1")
                .bind(token.hash().as_bytes())
                .fetch_optional(&mut *tx)
                .await?;
        if owner != Some((room_id.0, partner.as_str().to_owned())) {
            return Err(RoomError::UnknownToken);
        }

        let (room, created_at, key_check) = lock_room(&mut tx, room_id).await?;
        seal::verify_key_check(key, &key_check_data(room_id), &key_check)?;
        if matches!(
            room.status,
            RoomStatus::Created | RoomStatus::WaitingForPartner
        ) && is_overdue(created_at, now)
        {
            apply(
                &mut tx,
                &*self.compute,
                room_id,
                &room,
                &RoomEvent::TtlExpired,
                None,
                now,
            )
            .await?;
            tx.commit().await?;
            return Err(RoomError::Expired);
        }
        if matches!(room.status, RoomStatus::Opened | RoomStatus::Expired) {
            return Err(RoomError::Closed(room.status));
        }

        self.compute.check(input)?;
        let event = submit_event(&room, partner, level);
        let submitter = Submitter {
            partner,
            key,
            input,
        };
        let outcome = apply(
            &mut tx,
            &*self.compute,
            room_id,
            &room,
            &event,
            Some(submitter),
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    /// Expires every room still unopened `ROOM_TTL` after creation and deletes its sealed
    /// input. Returns how many rooms it expired.
    pub async fn expire_due(&self, now: OffsetDateTime) -> Result<u64, RoomError> {
        let mut tx = self.pool.begin().await?;
        let due: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM rooms
             WHERE status IN ('CREATED', 'WAITING_FOR_PARTNER') AND created_at <= $1
             ORDER BY created_at FOR UPDATE SKIP LOCKED",
        )
        .bind(now - ROOM_TTL)
        .fetch_all(&mut *tx)
        .await?;
        for id in &due {
            let room_id = RoomId(*id);
            let (room, _, _) = lock_room(&mut tx, room_id).await?;
            apply(
                &mut tx,
                &*self.compute,
                room_id,
                &room,
                &RoomEvent::TtlExpired,
                None,
                now,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(due.len() as u64)
    }

    /// Expires one room if it is still unopened `ROOM_TTL` after creation and deletes its sealed
    /// input. Unlike `expire_due`, it waits for a transaction that holds the room, so when it
    /// returns the room is either expired or no longer due. Returns whether it expired the room.
    pub async fn expire_room(
        &self,
        room_id: RoomId,
        now: OffsetDateTime,
    ) -> Result<bool, RoomError> {
        let mut tx = self.pool.begin().await?;
        let (room, created_at, _) = lock_room(&mut tx, room_id).await?;
        if !matches!(
            room.status,
            RoomStatus::Created | RoomStatus::WaitingForPartner
        ) || !is_overdue(created_at, now)
        {
            return Ok(false);
        }
        apply(
            &mut tx,
            &*self.compute,
            room_id,
            &room,
            &RoomEvent::TtlExpired,
            None,
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn show(&self, room_id: RoomId) -> Result<Option<RoomView>, RoomError> {
        let row: Option<ShowRow> = sqlx::query_as(
            "SELECT r.status, r.base_level, r.modules, r.created_at,
                (SELECT s.partner FROM sealed_inputs s WHERE s.room_id = r.id) AS sealed_by,
                (SELECT count(*) FROM participants p
                 WHERE p.room_id = r.id AND p.private_result IS NOT NULL)
                    + (r.shared_report IS NOT NULL)::int AS results_stored
             FROM rooms r WHERE r.id = $1",
        )
        .bind(room_id.0)
        .fetch_optional(&self.pool)
        .await?;
        let Some(ShowRow {
            status,
            base_level: base,
            modules,
            created_at,
            sealed_by,
            results_stored,
        }) = row
        else {
            return Ok(None);
        };
        let events: Vec<(String, Option<String>, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT event, from_status, to_status, created_at FROM room_events
             WHERE room_id = $1 ORDER BY id",
        )
        .bind(room_id.0)
        .fetch_all(&self.pool)
        .await?;
        Ok(Some(RoomView {
            id: room_id,
            status: decode(&status)?,
            level: VerificationLevel::from_names(&base, &modules).map_err(RoomError::Unreadable)?,
            sealed_by: sealed_by.as_deref().map(decode).transpose()?,
            results_stored,
            created_at,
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
        }))
    }
}

#[derive(sqlx::FromRow)]
struct ShowRow {
    status: String,
    base_level: String,
    modules: Vec<String>,
    created_at: OffsetDateTime,
    sealed_by: Option<String>,
    results_stored: i64,
}

/// Runs `event` against `room` and carries out its effects in order, then writes the new status.
async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    compute: &dyn Compute,
    room_id: RoomId,
    room: &Room,
    event: &RoomEvent,
    submitter: Option<Submitter<'_>>,
    now: OffsetDateTime,
) -> Result<SubmitOutcome, RoomError> {
    let (next, effects) = transition(room, event)?;
    let missing = || RoomError::Unreadable("a submit effect ran without a submitter".into());
    let mut shared = None;
    for effect in effects {
        match effect {
            Effect::SealInput => {
                let s = submitter.as_ref().ok_or_else(missing)?;
                let sealed = seal::seal(
                    s.key,
                    &associated_data(room_id, s.partner, &room.level),
                    &s.input.to_bytes(),
                );
                store_sealed(tx, room_id, s.partner, &sealed).await?;
            }
            Effect::OpenAndCompute => {
                let s = submitter.as_ref().ok_or_else(missing)?;
                let first = room.sealed_by.ok_or_else(missing)?;
                let sealed = load_sealed(tx, room_id).await?;
                let opened = PartnerInput::from_slice(&seal::open(
                    s.key,
                    &associated_data(room_id, first, &room.level),
                    &sealed,
                )?)
                .map_err(|_| RoomError::Unreadable("the waiting input could not be read".into()))?;
                let (a, b) = match s.partner {
                    Partner::A => (s.input, &opened),
                    Partner::B => (&opened, s.input),
                };
                let computed = compute.compute(a, b)?;
                store_private_results(tx, room_id, &computed).await?;
                shared = Some(computed.shared);
            }
            Effect::DeleteSealedInput => {
                sqlx::query("DELETE FROM sealed_inputs WHERE room_id = $1")
                    .bind(room_id.0)
                    .execute(&mut **tx)
                    .await?;
            }
            Effect::RecordEvent => {
                record_event(tx, room_id, event.kind(), Some(room.status), next, now).await?;
            }
        }
    }
    sqlx::query(
        "UPDATE rooms SET status = $2, shared_report = coalesce($3, shared_report), updated_at = $4
         WHERE id = $1",
    )
    .bind(room_id.0)
    .bind(next.as_str())
    .bind(shared.map(sqlx::types::Json))
    .bind(now)
    .execute(&mut **tx)
    .await?;
    tracing::debug!(
        room = %room_id.0,
        event = %event.kind(),
        from = %room.status,
        to = %next,
        "room transition"
    );
    Ok(SubmitOutcome {
        from: room.status,
        to: next,
    })
}

fn key_check_data(room_id: RoomId) -> Vec<u8> {
    format!("verifyco-room-key-check-v1:{}", room_id.0).into_bytes()
}

/// Binds a sealed input to its room, its partner, and the room's level, so a ciphertext copied to
/// another room or partner does not open.
fn associated_data(room_id: RoomId, partner: Partner, level: &VerificationLevel) -> Vec<u8> {
    format!("verifyco-room-v1:{}:{}:{level}", room_id.0, partner).into_bytes()
}

async fn lock_room(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
) -> Result<(Room, OffsetDateTime, Vec<u8>), RoomError> {
    let row: Option<LockedRow> = sqlx::query_as(
        "SELECT status, base_level, modules, created_at, key_check FROM rooms
         WHERE id = $1 FOR UPDATE",
    )
    .bind(room_id.0)
    .fetch_optional(&mut **tx)
    .await?;
    let LockedRow {
        status,
        base_level: base,
        modules,
        created_at,
        key_check,
    } = row.ok_or(RoomError::UnknownToken)?;
    let sealed_by: Option<String> =
        sqlx::query_scalar("SELECT partner FROM sealed_inputs WHERE room_id = $1")
            .bind(room_id.0)
            .fetch_optional(&mut **tx)
            .await?;
    Ok((
        Room {
            status: decode(&status)?,
            level: VerificationLevel::from_names(&base, &modules).map_err(RoomError::Unreadable)?,
            sealed_by: sealed_by.as_deref().map(decode).transpose()?,
        },
        created_at,
        key_check,
    ))
}

#[derive(sqlx::FromRow)]
struct LockedRow {
    status: String,
    base_level: String,
    modules: Vec<String>,
    created_at: OffsetDateTime,
    key_check: Vec<u8>,
}

async fn store_sealed(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    partner: Partner,
    sealed: &Sealed,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO sealed_inputs (room_id, partner, nonce, ciphertext) VALUES ($1, $2, $3, $4)
         ON CONFLICT (room_id) DO UPDATE
         SET partner = excluded.partner, nonce = excluded.nonce,
             ciphertext = excluded.ciphertext, created_at = now()",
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
) -> Result<Sealed, RoomError> {
    let (nonce, ciphertext): (Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT nonce, ciphertext FROM sealed_inputs WHERE room_id = $1")
            .bind(room_id.0)
            .fetch_one(&mut **tx)
            .await?;
    Ok(Sealed {
        nonce: nonce
            .try_into()
            .map_err(|_| RoomError::Unreadable("a stored nonce is not 12 bytes".into()))?,
        ciphertext,
    })
}

async fn store_private_results(
    tx: &mut Transaction<'_, Postgres>,
    room_id: RoomId,
    computed: &Computed,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE participants SET private_result = CASE partner WHEN 'a' THEN $2 ELSE $3 END
         WHERE room_id = $1",
    )
    .bind(room_id.0)
    .bind(sqlx::types::Json(&computed.private_a))
    .bind(sqlx::types::Json(&computed.private_b))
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

fn decode<T: std::str::FromStr<Err = String>>(raw: &str) -> Result<T, RoomError> {
    raw.parse().map_err(RoomError::Unreadable)
}
