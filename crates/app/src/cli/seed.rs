//! `verify room seed`: rooms with events for the funnel lanes and the perf probe. Test databases
//! only: stats cannot tell a seeded room from a real one.

use clap::Args;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::config::Config;
use crate::rooms::VerificationLevel;
use crate::rooms::state::ROOM_TTL;

/// Rooms per insert.
const SEED_BATCH: usize = 20_000;
/// How many seeded room ids the command prints.
const IDS_LISTED: usize = 20;

#[derive(Args)]
pub struct SeedArgs {
    /// How many rooms to add.
    count: usize,
    /// Create the rooms this many hours ago. Needs one of --opened-after-hours, --waiting, or
    /// --expired. Without any of them, seed a mix spread over the last 60 days.
    #[arg(long)]
    created_hours_ago: Option<f64>,
    /// The second partner submits this many hours after creation.
    #[arg(long, conflicts_with_all = ["waiting", "expired"])]
    opened_after_hours: Option<f64>,
    /// Only the first partner submits.
    #[arg(long, conflicts_with = "expired")]
    waiting: bool,
    /// Only the first partner submits, and the room expires 7 days after creation.
    #[arg(long)]
    expired: bool,
    /// Seed paid verified rooms with CONFIRMED payments.
    #[arg(long, conflicts_with_all = ["opened_after_hours", "expired"])]
    paid: bool,
    /// Seed overdue waiting rooms (8 days old, not yet expired) for `verify room expire`.
    #[arg(long, conflicts_with_all = ["opened_after_hours", "expired", "created_hours_ago"])]
    overdue: bool,
    /// Seed even though the database holds rooms that people used.
    #[arg(long)]
    force: bool,
}

/// One seeded room. Every seeded room gets a first submit 10 minutes after creation, or halfway
/// to its second submit when that comes sooner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedRoom {
    pub created: OffsetDateTime,
    pub second_after: Option<Duration>,
    pub expired: bool,
}

fn hours(h: f64) -> Duration {
    Duration::seconds_f64(h * 3600.0)
}

impl SeedArgs {
    fn rooms(&self, now: OffsetDateTime) -> Result<Vec<SeedRoom>, String> {
        if self.overdue {
            return Ok(vec![
                SeedRoom {
                    created: now - (ROOM_TTL + Duration::days(1)),
                    second_after: None,
                    expired: false,
                };
                self.count
            ]);
        }
        let outcome_given = self.opened_after_hours.is_some() || self.waiting || self.expired;
        if !outcome_given && !self.paid {
            if self.created_hours_ago.is_some() {
                return Err(
                    "--created-hours-ago needs --opened-after-hours, --waiting, or --expired"
                        .into(),
                );
            }
            return Ok((0..self.count).map(|i| mixed(i, now)).collect());
        }
        let ago = self.created_hours_ago.map_or_else(
            || match self.opened_after_hours {
                Some(gap) => hours(gap.max(0.0)) + Duration::hours(1),
                None if self.expired => ROOM_TTL + Duration::days(1),
                None => Duration::days(2),
            },
            hours,
        );
        if ago.is_negative() {
            return Err("--created-hours-ago cannot be negative".into());
        }
        let second_after = self.opened_after_hours.map(hours);
        if let Some(gap) = second_after
            && (gap.is_negative() || gap > ago)
        {
            return Err("--opened-after-hours must be between 0 and --created-hours-ago".into());
        }
        if self.expired && ago < ROOM_TTL {
            return Err("--expired needs --created-hours-ago of at least 168".into());
        }
        Ok(vec![
            SeedRoom {
                created: now - ago,
                second_after,
                expired: self.expired,
            };
            self.count
        ])
    }
}

/// The i-th room of the default mix: about 55% opened within 7 days, 5% opened late, and the rest
/// waiting or expired, created over the last 60 days.
fn mixed(i: usize, now: OffsetDateTime) -> SeedRoom {
    let i = i as i64;
    let ago = Duration::minutes(30 + (i * 7919) % (60 * 24 * 60));
    let (second_after, waiting) = match i % 20 {
        0..=10 => (Some(Duration::minutes(10 + (i * 131) % (150 * 60))), false),
        11 => (Some(Duration::hours(180)), false),
        _ => (None, true),
    };
    let second_after = second_after.map(|gap| gap.min(ago - Duration::minutes(1)));
    SeedRoom {
        created: now - ago,
        second_after,
        expired: waiting && ago >= ROOM_TTL,
    }
}

/// Inserts seeded rooms and their events. The rooms have no participants, so no page opens them.
pub async fn insert_seed(pool: &PgPool, rooms: &[SeedRoom]) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut ids = Vec::with_capacity(rooms.len());
    for batch in rooms.chunks(SEED_BATCH) {
        let mut tx = pool.begin().await?;
        let mut room_ids = Vec::with_capacity(batch.len());
        let mut statuses = Vec::with_capacity(batch.len());
        let mut created = Vec::with_capacity(batch.len());
        let mut ev_room = Vec::new();
        let mut ev_kind = Vec::new();
        let mut ev_from: Vec<Option<&str>> = Vec::new();
        let mut ev_to = Vec::new();
        let mut ev_at = Vec::new();
        let mut event = |room: Uuid,
                         kind: &'static str,
                         from: Option<&'static str>,
                         to: &'static str,
                         at: OffsetDateTime| {
            ev_room.push(room);
            ev_kind.push(kind);
            ev_from.push(from);
            ev_to.push(to);
            ev_at.push(at);
        };
        for room in batch {
            let id = Uuid::new_v4();
            let first = room.created
                + room.second_after.map_or(Duration::minutes(10), |gap| {
                    (gap / 2_i32).min(Duration::minutes(10))
                });
            event(id, "ROOM_CREATED", None, "CREATED", room.created);
            event(
                id,
                "FIRST_SUBMITTED",
                Some("CREATED"),
                "WAITING_FOR_PARTNER",
                first,
            );
            let status = if let Some(gap) = room.second_after {
                event(
                    id,
                    "SECOND_SUBMITTED",
                    Some("WAITING_FOR_PARTNER"),
                    "OPENED",
                    room.created + gap,
                );
                "OPENED"
            } else if room.expired {
                event(
                    id,
                    "TTL_EXPIRED",
                    Some("WAITING_FOR_PARTNER"),
                    "EXPIRED",
                    room.created + ROOM_TTL,
                );
                "EXPIRED"
            } else {
                "WAITING_FOR_PARTNER"
            };
            room_ids.push(id);
            statuses.push(status);
            created.push(room.created);
        }
        sqlx::query(
            "INSERT INTO rooms (id, status, base_level, key_check, shared_report, created_at, updated_at)
             SELECT id, status, 'SELF_TYPED', decode(repeat('00', 28), 'hex'),
                    CASE WHEN status = 'OPENED' THEN '{\"seeded\": true}'::jsonb END,
                    created_at, created_at
             FROM unnest($1::uuid[], $2::text[], $3::timestamptz[]) AS t (id, status, created_at)",
        )
        .bind(&room_ids)
        .bind(&statuses)
        .bind(&created)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, created_at)
             SELECT * FROM unnest($1::uuid[], $2::text[], $3::text[], $4::text[], $5::timestamptz[])",
        )
        .bind(&ev_room)
        .bind(&ev_kind)
        .bind(&ev_from)
        .bind(&ev_to)
        .bind(&ev_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        ids.extend(room_ids);
    }
    Ok(ids)
}

pub async fn insert_overdue_seed(
    pool: &PgPool,
    rooms: &[SeedRoom],
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut ids = Vec::with_capacity(rooms.len());
    for batch in rooms.chunks(SEED_BATCH) {
        let mut tx = pool.begin().await?;
        let mut room_ids = Vec::with_capacity(batch.len());
        let mut created = Vec::with_capacity(batch.len());
        for room in batch {
            room_ids.push(Uuid::new_v4());
            created.push(room.created);
        }
        sqlx::query(
            "INSERT INTO rooms (id, status, base_level, key_check, created_at, updated_at)
             SELECT id, 'CREATED', 'SELF_TYPED', decode(repeat('00', 28), 'hex'),
                    created_at, created_at
             FROM unnest($1::uuid[], $2::timestamptz[]) AS t (id, created_at)",
        )
        .bind(&room_ids)
        .bind(&created)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, created_at)
             SELECT id, 'ROOM_CREATED', NULL, 'CREATED', created_at
             FROM unnest($1::uuid[], $2::timestamptz[]) AS t (id, created_at)",
        )
        .bind(&room_ids)
        .bind(&created)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        ids.extend(room_ids);
    }
    Ok(ids)
}

pub async fn insert_paid_seed(
    pool: &PgPool,
    rooms: &[SeedRoom],
    price_won: i64,
    checks: &[&str],
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut ids = Vec::with_capacity(rooms.len());
    for batch in rooms.chunks(SEED_BATCH) {
        let mut tx = pool.begin().await?;
        let mut room_ids = Vec::with_capacity(batch.len());
        let mut created = Vec::with_capacity(batch.len());
        let mut pay_ids = Vec::with_capacity(batch.len());
        let mut pay_keys = Vec::with_capacity(batch.len());
        let mut ev_room = Vec::with_capacity(batch.len() * 2);
        let mut ev_kind = Vec::with_capacity(batch.len() * 2);
        let mut ev_from: Vec<Option<&str>> = Vec::with_capacity(batch.len() * 2);
        let mut ev_to = Vec::with_capacity(batch.len() * 2);
        let mut ev_at = Vec::with_capacity(batch.len() * 2);
        for room in batch {
            let room_id = Uuid::new_v4();
            let pay_id = Uuid::new_v4();
            room_ids.push(room_id);
            created.push(room.created);
            pay_ids.push(pay_id);
            pay_keys.push(format!("seed-pk-{pay_id}"));

            ev_room.push(room_id);
            ev_kind.push("ROOM_CREATED");
            ev_from.push(None);
            ev_to.push("PENDING_PAYMENT");
            ev_at.push(room.created);

            ev_room.push(room_id);
            ev_kind.push("PAYMENT_CONFIRMED");
            ev_from.push(Some("PENDING_PAYMENT"));
            ev_to.push("CREATED");
            ev_at.push(room.created);
        }
        sqlx::query(
            "INSERT INTO rooms (id, status, base_level, checks, key_check, created_at, paid_at, updated_at)
             SELECT id, 'CREATED', 'VERIFIED', $3::text[], decode(repeat('00', 28), 'hex'),
                    created_at, created_at, created_at
             FROM unnest($1::uuid[], $2::timestamptz[]) AS t (id, created_at)",
        )
        .bind(&room_ids)
        .bind(&created)
        .bind(checks)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, created_at)
             SELECT * FROM unnest($1::uuid[], $2::text[], $3::text[], $4::text[], $5::timestamptz[])",
        )
        .bind(&ev_room)
        .bind(&ev_kind)
        .bind(&ev_from)
        .bind(&ev_to)
        .bind(&ev_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO payments (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at)
             SELECT pay_id, room_id, 'fake', pay_key, $5, 'CONFIRMED', created_at, created_at
             FROM unnest($1::uuid[], $2::uuid[], $3::text[], $4::timestamptz[])
                 AS t (pay_id, room_id, pay_key, created_at)",
        )
        .bind(&pay_ids)
        .bind(&room_ids)
        .bind(&pay_keys)
        .bind(&created)
        .bind(price_won)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO fake_gateway_calls (operation, room_id, payment_key, amount_won, outcome, created_at)
             SELECT 'confirm', room_id, pay_key, $4, 'ok', created_at
             FROM unnest($1::uuid[], $2::text[], $3::timestamptz[])
                 AS t (room_id, pay_key, created_at)",
        )
        .bind(&room_ids)
        .bind(&pay_keys)
        .bind(&created)
        .bind(price_won)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        ids.extend(room_ids);
    }
    Ok(ids)
}

/// Seeds the rooms `args` describe and prints their ids.
pub async fn seed(
    pool: &PgPool,
    config: &Config,
    args: &SeedArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let used: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM participants)")
        .fetch_one(pool)
        .await?;
    if used && !args.force {
        return Err(
            "this database holds rooms that people used; seeded rooms would count as real ones. \
             Seed a test database, or pass --force"
                .into(),
        );
    }
    let rooms = args.rooms(OffsetDateTime::now_utc())?;
    let ids = if args.paid {
        let level = VerificationLevel::verified(config.verified_checks.iter().copied());
        let checks = level.check_names();
        insert_paid_seed(pool, &rooms, config.verified_price_won, &checks).await?
    } else if args.overdue {
        insert_overdue_seed(pool, &rooms).await?
    } else {
        insert_seed(pool, &rooms).await?
    };
    println!("seeded {} rooms", ids.len());
    for id in ids.iter().take(IDS_LISTED) {
        println!("  {id}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = time::macros::datetime!(2001-03-20 12:00 UTC);

    #[test]
    fn seed_arguments_are_checked() {
        let args =
            |created: Option<f64>, opened: Option<f64>, waiting: bool, expired: bool| SeedArgs {
                count: 2,
                created_hours_ago: created,
                opened_after_hours: opened,
                waiting,
                expired,
                paid: false,
                overdue: false,
                force: false,
            };
        let opened = args(Some(72.0), Some(5.0), false, false)
            .rooms(NOW)
            .unwrap();
        assert_eq!(opened.len(), 2);
        assert_eq!(opened[0].created, NOW - Duration::hours(72));
        assert_eq!(opened[0].second_after, Some(Duration::hours(5)));
        assert!(args(Some(1.0), Some(5.0), false, false).rooms(NOW).is_err());
        assert!(args(Some(100.0), None, false, true).rooms(NOW).is_err());
        assert!(args(Some(100.0), None, false, false).rooms(NOW).is_err());
        let mix = args(None, None, false, false).rooms(NOW).unwrap();
        for r in &mix {
            assert!(r.second_after.is_none_or(|gap| r.created + gap < NOW));
        }
    }
}
