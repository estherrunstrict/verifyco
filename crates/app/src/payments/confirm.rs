use serde::Deserialize;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use super::gateway::{
    ConfirmRequest, GatewayError, GatewayPaymentStatus, PaymentGateway, PaymentId, PaymentStatus,
    WebhookAuthError,
};
use super::refund::try_cancel_immediately;
use crate::rooms::state::{BaseLevel, RoomStatus, is_overdue};
use crate::rooms::{
    RoomError, RoomId, confirm_room_payment_in, expire_room_in, record_expired_refund_event_once_in,
};

const MAX_PAYMENT_KEY_LEN: usize = 200;
const MAX_EVENT_ID_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmInput {
    pub room_id: RoomId,
    pub payment_key: String,
    pub amount_won: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmed {
    Paid { payment_id: PaymentId },
    AlreadyPaid { payment_id: PaymentId },
}

#[derive(Debug, thiserror::Error)]
pub enum ConfirmError {
    #[error("room not found")]
    RoomNotFound,
    #[error("payment key is invalid")]
    InvalidPaymentKey,
    #[error("amount {requested} does not match the verified price {expected}")]
    AmountMismatch { expected: i64, requested: i64 },
    #[error("room cannot be paid")]
    NotPayable,
    #[error("payment key belongs to another room")]
    PaymentKeyMismatch,
    #[error("room was already paid; duplicate payment {payment_id:?} set to {status}")]
    DuplicateRefunded {
        payment_id: PaymentId,
        status: PaymentStatus,
    },
    #[error("room already expired; late payment {payment_id:?} set to {status}")]
    ExpiredRefunded {
        payment_id: PaymentId,
        status: PaymentStatus,
    },
    #[error(transparent)]
    Gateway(#[from] GatewayError),
    #[error(transparent)]
    Room(#[from] RoomError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub fn check_amount(expected: i64, requested: i64) -> Result<(), ConfirmError> {
    if expected == requested {
        Ok(())
    } else {
        Err(ConfirmError::AmountMismatch {
            expected,
            requested,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RejectReason {
    Duplicate,
    Expired,
}

enum PreCheck {
    Proceed,
    AlreadyPaid(PaymentId),
    AlreadyRejected {
        payment_id: PaymentId,
        status: PaymentStatus,
        reason: RejectReason,
    },
}

pub async fn confirm_payment(
    pool: &PgPool,
    gateway: &dyn PaymentGateway,
    expected_price_won: i64,
    input: ConfirmInput,
) -> Result<Confirmed, ConfirmError> {
    let payment_key = input.payment_key.trim().to_owned();
    if payment_key.is_empty() || payment_key.len() > MAX_PAYMENT_KEY_LEN {
        return Err(ConfirmError::InvalidPaymentKey);
    }
    check_amount(expected_price_won, input.amount_won)?;

    match pre_check_confirm(pool, &input, &payment_key).await? {
        PreCheck::AlreadyPaid(payment_id) => return Ok(Confirmed::AlreadyPaid { payment_id }),
        PreCheck::AlreadyRejected {
            payment_id,
            status,
            reason,
        } => {
            return Err(match reason {
                RejectReason::Duplicate => ConfirmError::DuplicateRefunded { payment_id, status },
                RejectReason::Expired => ConfirmError::ExpiredRefunded { payment_id, status },
            });
        }
        PreCheck::Proceed => {}
    }

    let confirmation = gateway
        .confirm(ConfirmRequest {
            room_id: input.room_id,
            payment_key: payment_key.clone(),
            amount_won: expected_price_won,
        })
        .await?;
    check_amount(expected_price_won, confirmation.amount_won)?;

    let commit_now = OffsetDateTime::now_utc();
    let mut tx = pool.begin().await?;
    let Some(mut room_row) = lock_room_payment_state(&mut tx, input.room_id).await? else {
        return Err(ConfirmError::RoomNotFound);
    };
    if let Some((existing_id, existing_room, existing_status)) =
        find_payment_by_key(&mut tx, &confirmation.payment_key).await?
    {
        return resolve_existing_payment(
            tx,
            input.room_id,
            room_row.status,
            existing_id,
            existing_room,
            &existing_status,
        )
        .await;
    }
    if room_row.base != BaseLevel::Verified {
        return Err(ConfirmError::NotPayable);
    }
    if room_row.status == RoomStatus::PendingPayment && is_overdue(room_row.ttl_anchor, commit_now)
    {
        expire_room_in(&mut tx, input.room_id, commit_now).await?;
        room_row.status = RoomStatus::Expired;
    }

    let has_confirmed = room_has_confirmed_payment(&mut tx, input.room_id).await?;
    if room_row.status == RoomStatus::PendingPayment && !has_confirmed {
        let payment_id = PaymentId(Uuid::new_v4());
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO payments
                (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, 'CONFIRMED', $6, $6)
             ON CONFLICT (payment_key) DO NOTHING
             RETURNING id",
        )
        .bind(payment_id.0)
        .bind(input.room_id.0)
        .bind(gateway.provider_name())
        .bind(&confirmation.payment_key)
        .bind(confirmation.amount_won)
        .bind(commit_now)
        .fetch_optional(&mut *tx)
        .await?;
        if inserted.is_none() {
            return handle_payment_key_conflict(
                tx,
                input.room_id,
                room_row.status,
                &confirmation.payment_key,
            )
            .await;
        }
        confirm_room_payment_in(&mut tx, input.room_id, commit_now).await?;
        tx.commit().await?;
        return Ok(Confirmed::Paid { payment_id });
    }

    let reason = if room_row.status == RoomStatus::Expired {
        RejectReason::Expired
    } else {
        RejectReason::Duplicate
    };
    let payment_id = PaymentId(Uuid::new_v4());
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO payments
            (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, 'REFUND_DUE', $6, $6)
         ON CONFLICT (payment_key) DO NOTHING
         RETURNING id",
    )
    .bind(payment_id.0)
    .bind(input.room_id.0)
    .bind(gateway.provider_name())
    .bind(&confirmation.payment_key)
    .bind(confirmation.amount_won)
    .bind(commit_now)
    .fetch_optional(&mut *tx)
    .await?;
    if inserted.is_none() {
        return handle_payment_key_conflict(
            tx,
            input.room_id,
            room_row.status,
            &confirmation.payment_key,
        )
        .await;
    }
    tx.commit().await?;

    let status = try_cancel_immediately(pool, gateway, payment_id, commit_now).await?;
    Err(match reason {
        RejectReason::Duplicate => ConfirmError::DuplicateRefunded { payment_id, status },
        RejectReason::Expired => ConfirmError::ExpiredRefunded { payment_id, status },
    })
}

async fn pre_check_confirm(
    pool: &PgPool,
    input: &ConfirmInput,
    payment_key: &str,
) -> Result<PreCheck, ConfirmError> {
    let mut tx = pool.begin().await?;
    if let Some((existing_id, existing_room, existing_status)) =
        find_payment_by_key(&mut tx, payment_key).await?
    {
        if existing_room != input.room_id.0 {
            return Err(ConfirmError::PaymentKeyMismatch);
        }
        let status = parse_status(&existing_status)?;
        if status == PaymentStatus::Confirmed {
            tx.commit().await?;
            return Ok(PreCheck::AlreadyPaid(PaymentId(existing_id)));
        }
        let room_status: Option<String> =
            sqlx::query_scalar("SELECT status FROM rooms WHERE id = $1")
                .bind(input.room_id.0)
                .fetch_optional(&mut *tx)
                .await?;
        let reason = if room_status.as_deref() == Some(RoomStatus::Expired.as_str()) {
            RejectReason::Expired
        } else {
            RejectReason::Duplicate
        };
        tx.commit().await?;
        return Ok(PreCheck::AlreadyRejected {
            payment_id: PaymentId(existing_id),
            status,
            reason,
        });
    }

    let base: Option<String> = sqlx::query_scalar("SELECT base_level FROM rooms WHERE id = $1")
        .bind(input.room_id.0)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(base) = base else {
        return Err(ConfirmError::RoomNotFound);
    };
    if base != BaseLevel::Verified.as_str() {
        return Err(ConfirmError::NotPayable);
    }
    tx.commit().await?;
    Ok(PreCheck::Proceed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookOutcome {
    Processed,
    Duplicate,
    Ignored,
}

#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    #[error(transparent)]
    Unauthorized(#[from] WebhookAuthError),
    #[error("invalid webhook payload")]
    InvalidPayload,
    #[error(transparent)]
    Gateway(#[from] GatewayError),
    #[error(transparent)]
    Room(#[from] RoomError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

#[derive(Deserialize)]
struct WebhookPayload {
    #[serde(alias = "eventId")]
    event_id: String,
    #[serde(alias = "paymentKey")]
    payment_key: Option<String>,
    data: Option<WebhookData>,
}

#[derive(Deserialize)]
struct WebhookData {
    #[serde(alias = "paymentKey")]
    payment_key: Option<String>,
}

pub async fn process_webhook(
    pool: &PgPool,
    gateway: &dyn PaymentGateway,
    expected_price_won: i64,
    signature: Option<&str>,
    raw_body: &[u8],
) -> Result<WebhookOutcome, WebhookError> {
    gateway.verify_webhook(signature, raw_body)?;

    let parsed: WebhookPayload =
        serde_json::from_slice(raw_body).map_err(|_| WebhookError::InvalidPayload)?;
    let event_id = parsed.event_id.trim().to_owned();
    let payment_key = parsed
        .payment_key
        .or_else(|| parsed.data.and_then(|d| d.payment_key))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default();
    if event_id.is_empty()
        || event_id.len() > MAX_EVENT_ID_LEN
        || payment_key.is_empty()
        || payment_key.len() > MAX_PAYMENT_KEY_LEN
    {
        return Err(WebhookError::InvalidPayload);
    }

    let now = OffsetDateTime::now_utc();
    let mut tx = pool.begin().await?;
    let inserted: Option<String> = sqlx::query_scalar(
        "INSERT INTO payment_webhooks (event_id, received_at)
         VALUES ($1, $2)
         ON CONFLICT (event_id) DO NOTHING
         RETURNING event_id",
    )
    .bind(&event_id)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if inserted.is_none() {
        tx.commit().await?;
        return Ok(WebhookOutcome::Duplicate);
    }

    let remote = match gateway.fetch(&payment_key).await {
        Ok(payment) => payment,
        Err(GatewayError::NotFound) => {
            mark_webhook_processed(&mut tx, &event_id, now).await?;
            tx.commit().await?;
            return Ok(WebhookOutcome::Ignored);
        }
        Err(err) => return Err(WebhookError::Gateway(err)),
    };

    let mut refund_after_commit: Option<PaymentId> = None;
    match remote.status {
        GatewayPaymentStatus::Done => {
            if remote.amount_won == expected_price_won
                && let Some(mut room_row) = lock_room_payment_state(&mut tx, remote.room_id).await?
                && room_row.base == BaseLevel::Verified
                && find_payment_by_key(&mut tx, &remote.payment_key)
                    .await?
                    .is_none()
            {
                if room_row.status == RoomStatus::PendingPayment
                    && is_overdue(room_row.ttl_anchor, now)
                {
                    expire_room_in(&mut tx, remote.room_id, now).await?;
                    room_row.status = RoomStatus::Expired;
                }
                let has_confirmed = room_has_confirmed_payment(&mut tx, remote.room_id).await?;
                let payment_id = PaymentId(Uuid::new_v4());
                if room_row.status == RoomStatus::PendingPayment && !has_confirmed {
                    let inserted: Option<Uuid> = sqlx::query_scalar(
                        "INSERT INTO payments
                            (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, 'CONFIRMED', $6, $6)
                         ON CONFLICT (payment_key) DO NOTHING
                         RETURNING id",
                    )
                    .bind(payment_id.0)
                    .bind(remote.room_id.0)
                    .bind(gateway.provider_name())
                    .bind(&remote.payment_key)
                    .bind(remote.amount_won)
                    .bind(now)
                    .fetch_optional(&mut *tx)
                    .await?;
                    if inserted.is_some() {
                        confirm_room_payment_in(&mut tx, remote.room_id, now).await?;
                    }
                } else {
                    let inserted: Option<Uuid> = sqlx::query_scalar(
                        "INSERT INTO payments
                            (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at)
                         VALUES ($1, $2, $3, $4, $5, 'REFUND_DUE', $6, $6)
                         ON CONFLICT (payment_key) DO NOTHING
                         RETURNING id",
                    )
                    .bind(payment_id.0)
                    .bind(remote.room_id.0)
                    .bind(gateway.provider_name())
                    .bind(&remote.payment_key)
                    .bind(remote.amount_won)
                    .bind(now)
                    .fetch_optional(&mut *tx)
                    .await?;
                    if inserted.is_some() {
                        refund_after_commit = Some(payment_id);
                    }
                }
            }
        }
        GatewayPaymentStatus::Canceled => {
            let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
                "SELECT id, room_id, status FROM payments WHERE payment_key = $1 FOR UPDATE",
            )
            .bind(&remote.payment_key)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some((id, room_id, status)) = row
                && status != PaymentStatus::Refunded.as_str()
            {
                sqlx::query(
                    "UPDATE payments
                     SET status = 'REFUNDED',
                         last_error_code = NULL,
                         refunded_at = coalesce(refunded_at, $2),
                         updated_at = $2
                     WHERE id = $1",
                )
                .bind(id)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                record_expired_refund_event_once_in(&mut tx, RoomId(room_id), now).await?;
            }
        }
        GatewayPaymentStatus::Aborted => {}
    }

    mark_webhook_processed(&mut tx, &event_id, now).await?;
    tx.commit().await?;

    if let Some(payment_id) = refund_after_commit {
        let _ = try_cancel_immediately(pool, gateway, payment_id, now).await;
    }
    Ok(WebhookOutcome::Processed)
}

struct RoomPaymentRow {
    status: RoomStatus,
    base: BaseLevel,
    ttl_anchor: OffsetDateTime,
}

async fn lock_room_payment_state(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    room_id: RoomId,
) -> Result<Option<RoomPaymentRow>, sqlx::Error> {
    let row: Option<(String, String, OffsetDateTime, Option<OffsetDateTime>)> = sqlx::query_as(
        "SELECT status, base_level, created_at, paid_at
         FROM rooms WHERE id = $1 FOR UPDATE",
    )
    .bind(room_id.0)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, base, created_at, paid_at)) = row else {
        return Ok(None);
    };
    let status: RoomStatus = status
        .parse()
        .map_err(|e: String| sqlx::Error::Decode(e.into()))?;
    let base: BaseLevel = base
        .parse()
        .map_err(|e: String| sqlx::Error::Decode(e.into()))?;
    Ok(Some(RoomPaymentRow {
        status,
        base,
        ttl_anchor: paid_at.unwrap_or(created_at),
    }))
}

async fn resolve_existing_payment(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    room_id: RoomId,
    room_status: RoomStatus,
    existing_id: Uuid,
    existing_room: Uuid,
    existing_status: &str,
) -> Result<Confirmed, ConfirmError> {
    if existing_room != room_id.0 {
        return Err(ConfirmError::PaymentKeyMismatch);
    }
    let status = parse_status(existing_status)?;
    tx.commit().await?;
    match status {
        PaymentStatus::Confirmed => Ok(Confirmed::AlreadyPaid {
            payment_id: PaymentId(existing_id),
        }),
        other if room_status == RoomStatus::Expired => Err(ConfirmError::ExpiredRefunded {
            payment_id: PaymentId(existing_id),
            status: other,
        }),
        other => Err(ConfirmError::DuplicateRefunded {
            payment_id: PaymentId(existing_id),
            status: other,
        }),
    }
}

async fn handle_payment_key_conflict(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    room_id: RoomId,
    room_status: RoomStatus,
    payment_key: &str,
) -> Result<Confirmed, ConfirmError> {
    let Some((existing_id, existing_room, existing_status)) =
        find_payment_by_key(&mut tx, payment_key).await?
    else {
        return Err(ConfirmError::PaymentKeyMismatch);
    };
    resolve_existing_payment(
        tx,
        room_id,
        room_status,
        existing_id,
        existing_room,
        &existing_status,
    )
    .await
}

async fn find_payment_by_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    payment_key: &str,
) -> Result<Option<(Uuid, Uuid, String)>, sqlx::Error> {
    sqlx::query_as("SELECT id, room_id, status FROM payments WHERE payment_key = $1")
        .bind(payment_key)
        .fetch_optional(&mut **tx)
        .await
}

async fn room_has_confirmed_payment(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    room_id: RoomId,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM payments WHERE room_id = $1 AND status = 'CONFIRMED')",
    )
    .bind(room_id.0)
    .fetch_one(&mut **tx)
    .await
}

async fn mark_webhook_processed(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    event_id: &str,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE payment_webhooks SET processed_at = $2 WHERE event_id = $1")
        .bind(event_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn parse_status(raw: &str) -> Result<PaymentStatus, sqlx::Error> {
    raw.parse()
        .map_err(|e: String| sqlx::Error::Decode(e.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_configured_price_passes() {
        assert!(check_amount(9_900, 9_900).is_ok());
        assert!(matches!(
            check_amount(9_900, 1_000),
            Err(ConfirmError::AmountMismatch {
                expected: 9_900,
                requested: 1_000,
            })
        ));
    }
}
