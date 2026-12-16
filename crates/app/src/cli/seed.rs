use clap::Args;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::config::Config;
use crate::rooms::VerificationLevel;
use crate::rooms::state::ROOM_TTL;

const SEED_BATCH: usize = 20_000;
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
    #[arg(long, conflicts_with_all = ["opened_after_hours", "expired", "verified"])]
    paid: bool,
    /// Seed verified rooms with payment, auth, hold, disclosure, and refresh events.
    #[arg(long, conflicts_with_all = ["paid", "overdue"])]
    verified: bool,
    /// Record a REPORT_REFRESHED event this many hours after the verified room opened.
    #[arg(long, requires_all = ["verified", "opened_after_hours"])]
    refreshed_after_hours: Option<f64>,
    /// Seed overdue waiting rooms (8 days old, not yet expired) for `verify room expire`.
    #[arg(long, conflicts_with_all = ["opened_after_hours", "expired", "created_hours_ago", "verified"])]
    overdue: bool,
    /// Seed even though the database holds rooms that people used.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifiedSeedKind {
    Opened {
        second_after: Duration,
        a_cancel_retries: u8,
        refresh_after_open: Option<Duration>,
    },
    HeldDisclosed {
        second_after: Duration,
        disclose_after_hold: Duration,
        refresh_after_open: Option<Duration>,
    },
    HeldUnresolved {
        second_after: Duration,
        expired: bool,
    },
    WaitingForB {
        b_fail: Option<&'static str>,
        expired: bool,
    },
    AuthFailedA {
        a_fail: &'static str,
        expired: bool,
    },
    Unpaid {
        expired: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedSeedRoom {
    pub created: OffsetDateTime,
    pub kind: VerifiedSeedKind,
}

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

    fn verified_rooms(&self, now: OffsetDateTime) -> Result<Vec<VerifiedSeedRoom>, String> {
        let outcome_given = self.opened_after_hours.is_some() || self.waiting || self.expired;
        if !outcome_given {
            if self.created_hours_ago.is_some() {
                return Err(
                    "--created-hours-ago needs --opened-after-hours, --waiting, or --expired"
                        .into(),
                );
            }
            return Ok((0..self.count).map(|i| mixed_verified(i, now)).collect());
        }
        let refresh = self.refreshed_after_hours.map(hours);
        if let Some(r) = refresh
            && r.is_negative()
        {
            return Err("--refreshed-after-hours cannot be negative".into());
        }
        let ago = self.created_hours_ago.map_or_else(
            || match self.opened_after_hours {
                Some(gap) => {
                    hours(gap.max(0.0)) + refresh.unwrap_or(Duration::ZERO) + Duration::hours(1)
                }
                None if self.expired => ROOM_TTL + Duration::days(1),
                None => Duration::days(2),
            },
            hours,
        );
        if ago.is_negative() {
            return Err("--created-hours-ago cannot be negative".into());
        }
        let kind = if let Some(gap_h) = self.opened_after_hours {
            let second_after = hours(gap_h);
            if second_after.is_negative() || second_after > ago {
                return Err(
                    "--opened-after-hours must be between 0 and --created-hours-ago".into(),
                );
            }
            if let Some(r) = refresh
                && second_after + r > ago
            {
                return Err(
                    "--opened-after-hours plus --refreshed-after-hours cannot exceed --created-hours-ago"
                        .into(),
                );
            }
            VerifiedSeedKind::Opened {
                second_after,
                a_cancel_retries: 0,
                refresh_after_open: refresh,
            }
        } else if self.expired {
            if ago < ROOM_TTL {
                return Err("--expired needs --created-hours-ago of at least 168".into());
            }
            VerifiedSeedKind::WaitingForB {
                b_fail: None,
                expired: true,
            }
        } else {
            VerifiedSeedKind::WaitingForB {
                b_fail: None,
                expired: false,
            }
        };
        Ok(vec![
            VerifiedSeedRoom {
                created: now - ago,
                kind,
            };
            self.count
        ])
    }
}

fn mixed_verified(i: usize, now: OffsetDateTime) -> VerifiedSeedRoom {
    let i = i as i64;
    let ago = Duration::minutes(30 + (i * 7919) % (60 * 24 * 60));
    let created = now - ago;
    let clamped_gap = |raw: Duration| {
        raw.min(ago - Duration::minutes(1))
            .max(Duration::minutes(1))
    };
    let kind = match i % 20 {
        0..=8 => {
            let second_after = clamped_gap(Duration::minutes(10 + (i * 131) % (150 * 60)));
            let a_cancel_retries = u8::from(i % 20 == 0);
            let refresh_after_open = match i % 20 {
                1 if second_after + Duration::hours(25) < ago => Some(Duration::hours(25)),
                2 if second_after + Duration::hours(12) < ago => Some(Duration::hours(12)),
                _ => None,
            };
            VerifiedSeedKind::Opened {
                second_after,
                a_cancel_retries,
                refresh_after_open,
            }
        }
        9..=10 => {
            let second_after = clamped_gap(Duration::minutes(10 + (i * 131) % (120 * 60)));
            let max_disclose = (ago - second_after - Duration::minutes(1)).max(Duration::ZERO);
            let disclose_after_hold = Duration::minutes(30).min(max_disclose);
            let refresh_after_open =
                if i % 20 == 9 && second_after + disclose_after_hold + Duration::hours(25) < ago {
                    Some(Duration::hours(25))
                } else {
                    None
                };
            VerifiedSeedKind::HeldDisclosed {
                second_after,
                disclose_after_hold,
                refresh_after_open,
            }
        }
        11 => VerifiedSeedKind::Opened {
            second_after: clamped_gap(Duration::hours(180)),
            a_cancel_retries: 0,
            refresh_after_open: None,
        },
        12 => VerifiedSeedKind::HeldUnresolved {
            second_after: clamped_gap(Duration::minutes(20 + (i * 97) % (72 * 60))),
            expired: ago >= ROOM_TTL,
        },
        13 => VerifiedSeedKind::WaitingForB {
            b_fail: Some("timeout"),
            expired: ago >= ROOM_TTL,
        },
        14 => VerifiedSeedKind::WaitingForB {
            b_fail: Some("provider_error"),
            expired: ago >= ROOM_TTL,
        },
        15 => VerifiedSeedKind::WaitingForB {
            b_fail: Some("session_expired"),
            expired: ago >= ROOM_TTL,
        },
        16 => VerifiedSeedKind::WaitingForB {
            b_fail: None,
            expired: ago >= ROOM_TTL,
        },
        17..=18 => VerifiedSeedKind::AuthFailedA {
            a_fail: "cancelled",
            expired: ago >= ROOM_TTL,
        },
        _ => VerifiedSeedKind::Unpaid {
            expired: ago >= ROOM_TTL,
        },
    };
    VerifiedSeedRoom { created, kind }
}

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

struct VerifiedBatch {
    room_ids: Vec<Uuid>,
    statuses: Vec<&'static str>,
    hold_states: Vec<Option<&'static str>>,
    created_ats: Vec<OffsetDateTime>,
    paid_ats: Vec<Option<OffsetDateTime>>,
    opened_ats: Vec<Option<OffsetDateTime>>,
    pay_ids: Vec<Uuid>,
    pay_rooms: Vec<Uuid>,
    pay_keys: Vec<String>,
    pay_statuses: Vec<&'static str>,
    pay_created: Vec<OffsetDateTime>,
    pay_refunded: Vec<Option<OffsetDateTime>>,
    ev_room: Vec<Uuid>,
    ev_kind: Vec<&'static str>,
    ev_from: Vec<Option<&'static str>>,
    ev_to: Vec<&'static str>,
    ev_partner: Vec<Option<&'static str>>,
    ev_reason: Vec<Option<&'static str>>,
    ev_at: Vec<OffsetDateTime>,
}

impl VerifiedBatch {
    fn with_capacity(n: usize) -> Self {
        Self {
            room_ids: Vec::with_capacity(n),
            statuses: Vec::with_capacity(n),
            hold_states: Vec::with_capacity(n),
            created_ats: Vec::with_capacity(n),
            paid_ats: Vec::with_capacity(n),
            opened_ats: Vec::with_capacity(n),
            pay_ids: Vec::with_capacity(n),
            pay_rooms: Vec::with_capacity(n),
            pay_keys: Vec::with_capacity(n),
            pay_statuses: Vec::with_capacity(n),
            pay_created: Vec::with_capacity(n),
            pay_refunded: Vec::with_capacity(n),
            ev_room: Vec::with_capacity(n * 6),
            ev_kind: Vec::with_capacity(n * 6),
            ev_from: Vec::with_capacity(n * 6),
            ev_to: Vec::with_capacity(n * 6),
            ev_partner: Vec::with_capacity(n * 6),
            ev_reason: Vec::with_capacity(n * 6),
            ev_at: Vec::with_capacity(n * 6),
        }
    }

    fn ev(
        &mut self,
        room: Uuid,
        kind: &'static str,
        from: Option<&'static str>,
        to: &'static str,
        at: OffsetDateTime,
    ) {
        self.ev_room.push(room);
        self.ev_kind.push(kind);
        self.ev_from.push(from);
        self.ev_to.push(to);
        self.ev_partner.push(None);
        self.ev_reason.push(None);
        self.ev_at.push(at);
    }

    fn auth_started(
        &mut self,
        room: Uuid,
        status: &'static str,
        partner: &'static str,
        at: OffsetDateTime,
    ) {
        self.ev_room.push(room);
        self.ev_kind.push("AUTH_STARTED");
        self.ev_from.push(Some(status));
        self.ev_to.push(status);
        self.ev_partner.push(Some(partner));
        self.ev_reason.push(None);
        self.ev_at.push(at);
    }

    fn auth_failed(
        &mut self,
        room: Uuid,
        status: &'static str,
        partner: &'static str,
        reason: &'static str,
        at: OffsetDateTime,
    ) {
        self.ev_room.push(room);
        self.ev_kind.push("AUTH_FAILED");
        self.ev_from.push(Some(status));
        self.ev_to.push(status);
        self.ev_partner.push(Some(partner));
        self.ev_reason.push(Some(reason));
        self.ev_at.push(at);
    }

    fn payment(
        &mut self,
        room: Uuid,
        created: OffsetDateTime,
        refunded_at: Option<OffsetDateTime>,
    ) {
        let pay_id = Uuid::new_v4();
        self.pay_ids.push(pay_id);
        self.pay_rooms.push(room);
        self.pay_keys.push(format!("seed-pk-{pay_id}"));
        self.pay_statuses.push(if refunded_at.is_some() {
            "REFUNDED"
        } else {
            "CONFIRMED"
        });
        self.pay_created.push(created);
        self.pay_refunded.push(refunded_at);
    }

    fn push_paid_first(&mut self, id: Uuid, created: OffsetDateTime, first: OffsetDateTime) {
        self.ev(
            id,
            "PAYMENT_CONFIRMED",
            Some("PENDING_PAYMENT"),
            "CREATED",
            created,
        );
        self.auth_started(id, "CREATED", "a", first);
        self.ev(
            id,
            "FIRST_SUBMITTED",
            Some("CREATED"),
            "WAITING_FOR_PARTNER",
            first,
        );
    }

    fn finish_paid_or_expire(
        &mut self,
        id: Uuid,
        created: OffsetDateTime,
        from_status: &'static str,
        live_hold: Option<&'static str>,
        expired: bool,
    ) -> (
        &'static str,
        Option<&'static str>,
        Option<OffsetDateTime>,
        Option<OffsetDateTime>,
    ) {
        if expired {
            let exp = created + ROOM_TTL;
            self.ev(id, "TTL_EXPIRED", Some(from_status), "EXPIRED", exp);
            self.ev(id, "REFUNDED", Some("EXPIRED"), "EXPIRED", exp);
            self.payment(id, created, Some(exp));
            ("EXPIRED", None, Some(created), None)
        } else {
            self.payment(id, created, None);
            (from_status, live_hold, Some(created), None)
        }
    }
}

pub async fn insert_verified_seed(
    pool: &PgPool,
    rooms: &[VerifiedSeedRoom],
    price_won: i64,
    checks: &[&str],
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut ids = Vec::with_capacity(rooms.len());
    for batch in rooms.chunks(SEED_BATCH) {
        let mut tx = pool.begin().await?;
        let mut b = VerifiedBatch::with_capacity(batch.len());

        for room in batch {
            let id = Uuid::new_v4();
            let c = room.created;
            b.ev(id, "ROOM_CREATED", None, "PENDING_PAYMENT", c);

            let (status, hold_state, paid_at, opened_at) = match room.kind {
                VerifiedSeedKind::Opened {
                    second_after,
                    a_cancel_retries,
                    refresh_after_open,
                } => {
                    let first = c + (second_after / 2_i32).min(Duration::minutes(10));
                    let second = c + second_after;
                    b.ev(
                        id,
                        "PAYMENT_CONFIRMED",
                        Some("PENDING_PAYMENT"),
                        "CREATED",
                        c,
                    );
                    for _ in 0..a_cancel_retries {
                        b.auth_started(id, "CREATED", "a", c);
                        b.auth_failed(id, "CREATED", "a", "cancelled", c);
                    }
                    b.auth_started(id, "CREATED", "a", first);
                    b.ev(
                        id,
                        "FIRST_SUBMITTED",
                        Some("CREATED"),
                        "WAITING_FOR_PARTNER",
                        first,
                    );
                    b.auth_started(id, "WAITING_FOR_PARTNER", "b", second);
                    b.ev(
                        id,
                        "SECOND_SUBMITTED",
                        Some("WAITING_FOR_PARTNER"),
                        "OPENED",
                        second,
                    );
                    if let Some(gap) = refresh_after_open {
                        b.ev(
                            id,
                            "REPORT_REFRESHED",
                            Some("OPENED"),
                            "OPENED",
                            second + gap,
                        );
                    }
                    b.payment(id, c, None);
                    ("OPENED", None, Some(c), Some(second))
                }
                VerifiedSeedKind::HeldDisclosed {
                    second_after,
                    disclose_after_hold,
                    refresh_after_open,
                } => {
                    let first = c + (second_after / 2_i32).min(Duration::minutes(10));
                    let second = c + second_after;
                    let disclosed = second + disclose_after_hold;
                    b.push_paid_first(id, c, first);
                    b.auth_started(id, "WAITING_FOR_PARTNER", "b", second);
                    b.ev(
                        id,
                        "SECOND_SUBMITTED",
                        Some("WAITING_FOR_PARTNER"),
                        "WAITING_FOR_PARTNER",
                        second,
                    );
                    b.ev(
                        id,
                        "HOLD_REQUIRED",
                        Some("WAITING_FOR_PARTNER"),
                        "HELD",
                        second,
                    );
                    b.ev(id, "DISCLOSED", Some("HELD"), "OPENED", disclosed);
                    if let Some(gap) = refresh_after_open {
                        b.ev(
                            id,
                            "REPORT_REFRESHED",
                            Some("OPENED"),
                            "OPENED",
                            disclosed + gap,
                        );
                    }
                    b.payment(id, c, None);
                    ("OPENED", None, Some(c), Some(disclosed))
                }
                VerifiedSeedKind::HeldUnresolved {
                    second_after,
                    expired,
                } => {
                    let first = c + (second_after / 2_i32).min(Duration::minutes(10));
                    let second = c + second_after;
                    b.push_paid_first(id, c, first);
                    b.auth_started(id, "WAITING_FOR_PARTNER", "b", second);
                    b.ev(
                        id,
                        "SECOND_SUBMITTED",
                        Some("WAITING_FOR_PARTNER"),
                        "WAITING_FOR_PARTNER",
                        second,
                    );
                    b.ev(
                        id,
                        "HOLD_REQUIRED",
                        Some("WAITING_FOR_PARTNER"),
                        "HELD",
                        second,
                    );
                    b.finish_paid_or_expire(id, c, "HELD", Some("FLAGGED_A"), expired)
                }
                VerifiedSeedKind::WaitingForB { b_fail, expired } => {
                    let first = c + Duration::minutes(10);
                    b.push_paid_first(id, c, first);
                    if let Some(reason) = b_fail {
                        let fail_at = first + Duration::minutes(5);
                        b.auth_started(id, "WAITING_FOR_PARTNER", "b", fail_at);
                        b.auth_failed(id, "WAITING_FOR_PARTNER", "b", reason, fail_at);
                    }
                    b.finish_paid_or_expire(id, c, "WAITING_FOR_PARTNER", None, expired)
                }
                VerifiedSeedKind::AuthFailedA { a_fail, expired } => {
                    let fail_at = c + Duration::minutes(5);
                    b.ev(
                        id,
                        "PAYMENT_CONFIRMED",
                        Some("PENDING_PAYMENT"),
                        "CREATED",
                        c,
                    );
                    b.auth_started(id, "CREATED", "a", fail_at);
                    b.auth_failed(id, "CREATED", "a", a_fail, fail_at);
                    b.finish_paid_or_expire(id, c, "CREATED", None, expired)
                }
                VerifiedSeedKind::Unpaid { expired } => {
                    if expired {
                        b.ev(
                            id,
                            "TTL_EXPIRED",
                            Some("PENDING_PAYMENT"),
                            "EXPIRED",
                            c + ROOM_TTL,
                        );
                        ("EXPIRED", None, None, None)
                    } else {
                        ("PENDING_PAYMENT", None, None, None)
                    }
                }
            };

            b.room_ids.push(id);
            b.statuses.push(status);
            b.hold_states.push(hold_state);
            b.created_ats.push(c);
            b.paid_ats.push(paid_at);
            b.opened_ats.push(opened_at);
        }

        sqlx::query(
            "INSERT INTO rooms
                 (id, status, base_level, checks, hold_state, key_check, created_at, paid_at, opened_at, updated_at)
             SELECT id, status, 'VERIFIED', $7::text[], hold_state, decode(repeat('00', 28), 'hex'),
                    created_at, paid_at, opened_at, created_at
             FROM unnest($1::uuid[], $2::text[], $3::text[], $4::timestamptz[], $5::timestamptz[], $6::timestamptz[])
                 AS t (id, status, hold_state, created_at, paid_at, opened_at)",
        )
        .bind(&b.room_ids)
        .bind(&b.statuses)
        .bind(&b.hold_states)
        .bind(&b.created_ats)
        .bind(&b.paid_ats)
        .bind(&b.opened_ats)
        .bind(checks)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, partner, reason, created_at)
             SELECT * FROM unnest($1::uuid[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[], $7::timestamptz[])",
        )
        .bind(&b.ev_room)
        .bind(&b.ev_kind)
        .bind(&b.ev_from)
        .bind(&b.ev_to)
        .bind(&b.ev_partner)
        .bind(&b.ev_reason)
        .bind(&b.ev_at)
        .execute(&mut *tx)
        .await?;

        if !b.pay_ids.is_empty() {
            sqlx::query(
                "INSERT INTO payments (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at, refunded_at)
                 SELECT pay_id, room_id, 'fake', pay_key, $7, status, created_at, coalesce(refunded_at, created_at), refunded_at
                 FROM unnest($1::uuid[], $2::uuid[], $3::text[], $4::text[], $5::timestamptz[], $6::timestamptz[])
                     AS t (pay_id, room_id, pay_key, status, created_at, refunded_at)",
            )
            .bind(&b.pay_ids)
            .bind(&b.pay_rooms)
            .bind(&b.pay_keys)
            .bind(&b.pay_statuses)
            .bind(&b.pay_created)
            .bind(&b.pay_refunded)
            .bind(price_won)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        ids.extend(b.room_ids);
    }
    Ok(ids)
}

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
    let now = OffsetDateTime::now_utc();
    let ids = if args.verified {
        let rooms = args.verified_rooms(now)?;
        let level = VerificationLevel::verified(config.verified_checks.iter().copied());
        let checks = level.check_names();
        insert_verified_seed(pool, &rooms, config.verified_price_won, &checks).await?
    } else if args.paid {
        let rooms = args.rooms(now)?;
        let level = VerificationLevel::verified(config.verified_checks.iter().copied());
        let checks = level.check_names();
        insert_paid_seed(pool, &rooms, config.verified_price_won, &checks).await?
    } else if args.overdue {
        let rooms = args.rooms(now)?;
        insert_overdue_seed(pool, &rooms).await?
    } else {
        let rooms = args.rooms(now)?;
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
                verified: false,
                refreshed_after_hours: None,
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

    #[test]
    fn verified_seed_arguments_are_checked() {
        let vargs = |created: Option<f64>,
                     opened: Option<f64>,
                     refresh: Option<f64>,
                     waiting: bool,
                     expired: bool| SeedArgs {
            count: 20,
            created_hours_ago: created,
            opened_after_hours: opened,
            waiting,
            expired,
            paid: false,
            verified: true,
            refreshed_after_hours: refresh,
            overdue: false,
            force: false,
        };
        let refreshed = vargs(None, Some(1.0), Some(25.0), false, false)
            .verified_rooms(NOW)
            .unwrap();
        assert_eq!(refreshed[0].created, NOW - Duration::hours(27));
        assert!(matches!(
            refreshed[0].kind,
            VerifiedSeedKind::Opened {
                refresh_after_open: Some(r),
                ..
            } if r == Duration::hours(25)
        ));
        assert!(
            vargs(Some(20.0), Some(1.0), Some(25.0), false, false)
                .verified_rooms(NOW)
                .is_err()
        );
        assert!(
            vargs(Some(30.0), Some(1.0), Some(-1.0), false, false)
                .verified_rooms(NOW)
                .is_err()
        );
        let mix = vargs(None, None, None, false, false)
            .verified_rooms(NOW)
            .unwrap();
        assert_eq!(mix.len(), 20);
        assert!(
            mix.iter()
                .any(|r| matches!(r.kind, VerifiedSeedKind::HeldDisclosed { .. }))
        );
        assert!(
            mix.iter()
                .any(|r| matches!(r.kind, VerifiedSeedKind::HeldUnresolved { .. }))
        );
        assert!(
            mix.iter()
                .any(|r| matches!(r.kind, VerifiedSeedKind::Unpaid { .. }))
        );
    }
}
