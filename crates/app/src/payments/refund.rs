use std::time::Duration;

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use super::gateway::{
    CancelRequest, PaymentGateway, PaymentId, PaymentStatus, refund_idempotency_key,
};
use crate::rooms::{RoomId, record_expired_refund_event_once_in};

pub const MAX_REFUND_ATTEMPTS: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundPolicy {
    pub max_attempts: i32,
    pub base_backoff: Duration,
}

impl RefundPolicy {
    pub fn with_backoff(base_backoff: Duration) -> Self {
        Self {
            max_attempts: MAX_REFUND_ATTEMPTS,
            base_backoff,
        }
    }
}

impl Default for RefundPolicy {
    fn default() -> Self {
        Self::with_backoff(Duration::from_millis(100))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RefundSweepReport {
    pub refunded: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentRow {
    pub id: PaymentId,
    pub room_id: RoomId,
    pub provider: String,
    pub amount_won: i64,
    pub status: PaymentStatus,
    pub attempts: i32,
    pub last_error_code: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub refunded_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryOutcome {
    Refunded { attempts: i32 },
    AlreadyRefunded,
    StillFailed { attempts: i32, code: String },
}

#[derive(Debug, thiserror::Error)]
pub enum RefundError {
    #[error("payment {0} not found")]
    NotFound(Uuid),
    #[error("payment is {0} and cannot be retried")]
    NotRetryable(PaymentStatus),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

pub async fn try_cancel_immediately(
    pool: &PgPool,
    gateway: &dyn PaymentGateway,
    payment_id: PaymentId,
    now: OffsetDateTime,
) -> Result<PaymentStatus, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, String, i64, i32)> = sqlx::query_as(
        "SELECT room_id, payment_key, amount_won, attempts
         FROM payments
         WHERE id = $1 AND status = 'REFUND_DUE'
         FOR UPDATE SKIP LOCKED",
    )
    .bind(payment_id.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((room_id, payment_key, amount_won, attempts)) = row else {
        let current: Option<String> =
            sqlx::query_scalar("SELECT status FROM payments WHERE id = $1")
                .bind(payment_id.0)
                .fetch_optional(&mut *tx)
                .await?;
        tx.commit().await?;
        return match current.as_deref().and_then(|s| s.parse().ok()) {
            Some(status) => Ok(status),
            None => Ok(PaymentStatus::RefundDue),
        };
    };

    let next_attempts = attempts + 1;
    let cancel_result = gateway
        .cancel(CancelRequest {
            room_id: RoomId(room_id),
            payment_key,
            amount_won,
            idempotency_key: refund_idempotency_key(payment_id),
        })
        .await;
    match cancel_result {
        Ok(_) => {
            sqlx::query(
                "UPDATE payments
                 SET status = 'REFUNDED',
                     attempts = $2,
                     last_error_code = NULL,
                     refunded_at = $3,
                     updated_at = $3
                 WHERE id = $1",
            )
            .bind(payment_id.0)
            .bind(next_attempts)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            record_expired_refund_event_once_in(&mut tx, RoomId(room_id), now).await?;
            tx.commit().await?;
            Ok(PaymentStatus::Refunded)
        }
        Err(err) => {
            let code = err.code().to_owned();
            sqlx::query(
                "UPDATE payments
                 SET attempts = $2, last_error_code = $3, updated_at = $4
                 WHERE id = $1",
            )
            .bind(payment_id.0)
            .bind(next_attempts)
            .bind(&code)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(PaymentStatus::RefundDue)
        }
    }
}

/// Processes every `REFUND_DUE` payment under a `FOR UPDATE SKIP LOCKED` row lock, retrying up to
/// `policy.max_attempts` times with exponential backoff before marking `REFUND_FAILED`.
pub async fn sweep_due(
    pool: &PgPool,
    gateway: &dyn PaymentGateway,
    policy: &RefundPolicy,
    now: OffsetDateTime,
) -> Result<RefundSweepReport, sqlx::Error> {
    let mut report = RefundSweepReport::default();
    let max_attempts = policy.max_attempts.max(1);

    loop {
        let mut tx = pool.begin().await?;
        let next: Option<(Uuid, Uuid, String, i64, i32, Option<String>)> = sqlx::query_as(
            "SELECT id, room_id, payment_key, amount_won, attempts, last_error_code
             FROM payments
             WHERE status = 'REFUND_DUE'
             ORDER BY updated_at, id
             FOR UPDATE SKIP LOCKED
             LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, room_id, payment_key, amount_won, mut attempts, existing_error)) = next
        else {
            tx.commit().await?;
            break;
        };

        let payment_id = PaymentId(id);
        let idempotency_key = refund_idempotency_key(payment_id);
        let mut succeeded = false;
        let mut last_code = existing_error.unwrap_or_else(|| String::from("UNKNOWN"));

        while attempts < max_attempts {
            attempts += 1;
            let res = gateway
                .cancel(CancelRequest {
                    room_id: RoomId(room_id),
                    payment_key: payment_key.clone(),
                    amount_won,
                    idempotency_key: idempotency_key.clone(),
                })
                .await;
            match res {
                Ok(_) => {
                    sqlx::query(
                        "UPDATE payments
                         SET status = 'REFUNDED',
                             attempts = $2,
                             last_error_code = NULL,
                             refunded_at = $3,
                             updated_at = $3
                         WHERE id = $1",
                    )
                    .bind(payment_id.0)
                    .bind(attempts)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                    record_expired_refund_event_once_in(&mut tx, RoomId(room_id), now).await?;
                    succeeded = true;
                    break;
                }
                Err(err) => {
                    last_code = err.code().to_owned();
                    if attempts < max_attempts && !policy.base_backoff.is_zero() {
                        let shift = (attempts - 1).clamp(0, 10) as u32;
                        let delay = policy.base_backoff.saturating_mul(1u32 << shift);
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }

        if succeeded {
            tx.commit().await?;
            report.refunded += 1;
        } else {
            sqlx::query(
                "UPDATE payments
                 SET status = 'REFUND_FAILED',
                     attempts = $2,
                     last_error_code = $3,
                     updated_at = $4
                 WHERE id = $1",
            )
            .bind(payment_id.0)
            .bind(attempts)
            .bind(&last_code)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            tracing::error!("refund failed payment={} code={}", payment_id.0, last_code);
            report.failed += 1;
        }
    }

    Ok(report)
}

/// Retries a single `REFUND_FAILED` (or `REFUND_DUE`) payment using its original idempotency key.
pub async fn retry_refund(
    pool: &PgPool,
    gateway: &dyn PaymentGateway,
    payment_id: PaymentId,
    now: OffsetDateTime,
) -> Result<RetryOutcome, RefundError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, String, i64, String, i32)> = sqlx::query_as(
        "SELECT room_id, payment_key, amount_won, status, attempts
         FROM payments
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(payment_id.0)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((room_id, payment_key, amount_won, status_raw, attempts)) = row else {
        return Err(RefundError::NotFound(payment_id.0));
    };
    let status: PaymentStatus = status_raw
        .parse()
        .map_err(|e: String| sqlx::Error::Decode(e.into()))?;
    match status {
        PaymentStatus::Refunded => {
            tx.commit().await?;
            return Ok(RetryOutcome::AlreadyRefunded);
        }
        PaymentStatus::Confirmed => return Err(RefundError::NotRetryable(status)),
        PaymentStatus::RefundDue | PaymentStatus::RefundFailed => {}
    }

    let next_attempts = attempts + 1;
    let res = gateway
        .cancel(CancelRequest {
            room_id: RoomId(room_id),
            payment_key,
            amount_won,
            idempotency_key: refund_idempotency_key(payment_id),
        })
        .await;
    match res {
        Ok(_) => {
            sqlx::query(
                "UPDATE payments
                 SET status = 'REFUNDED',
                     attempts = $2,
                     last_error_code = NULL,
                     refunded_at = $3,
                     updated_at = $3
                 WHERE id = $1",
            )
            .bind(payment_id.0)
            .bind(next_attempts)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            record_expired_refund_event_once_in(&mut tx, RoomId(room_id), now).await?;
            tx.commit().await?;
            Ok(RetryOutcome::Refunded {
                attempts: next_attempts,
            })
        }
        Err(err) => {
            let code = err.code().to_owned();
            sqlx::query(
                "UPDATE payments
                 SET status = 'REFUND_FAILED',
                     attempts = $2,
                     last_error_code = $3,
                     updated_at = $4
                 WHERE id = $1",
            )
            .bind(payment_id.0)
            .bind(next_attempts)
            .bind(&code)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            tracing::error!("refund failed payment={} code={}", payment_id.0, code);
            Ok(RetryOutcome::StillFailed {
                attempts: next_attempts,
                code,
            })
        }
    }
}

#[derive(sqlx::FromRow)]
struct PaymentDbRow {
    id: Uuid,
    room_id: Uuid,
    provider: String,
    amount_won: i64,
    status: String,
    attempts: i32,
    last_error_code: Option<String>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    refunded_at: Option<OffsetDateTime>,
}

pub async fn list_payments(
    pool: &PgPool,
    failed_only: bool,
) -> Result<Vec<PaymentRow>, sqlx::Error> {
    let rows: Vec<PaymentDbRow> = if failed_only {
        sqlx::query_as(
            "SELECT id, room_id, provider, amount_won, status, attempts, last_error_code,
                    created_at, updated_at, refunded_at
             FROM payments
             WHERE status = 'REFUND_FAILED'
             ORDER BY updated_at DESC, id DESC",
        )
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id, room_id, provider, amount_won, status, attempts, last_error_code,
                    created_at, updated_at, refunded_at
             FROM payments
             ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(pool)
        .await?
    };
    rows.into_iter()
        .map(|row| {
            let status: PaymentStatus = row
                .status
                .parse()
                .map_err(|e: String| sqlx::Error::Decode(e.into()))?;
            Ok(PaymentRow {
                id: PaymentId(row.id),
                room_id: RoomId(row.room_id),
                provider: row.provider,
                amount_won: row.amount_won,
                status,
                attempts: row.attempts,
                last_error_code: row.last_error_code,
                created_at: row.created_at,
                updated_at: row.updated_at,
                refunded_at: row.refunded_at,
            })
        })
        .collect()
}
