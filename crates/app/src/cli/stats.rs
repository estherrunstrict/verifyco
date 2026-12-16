use std::fmt::Write;

use clap::Args;
use sqlx::postgres::PgPoolOptions;
use sqlx::{FromRow, PgPool};
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};
use uuid::Uuid;

use crate::config::Config;
use crate::rooms::state::{BaseLevel, ROOM_TTL};

const PENDING_LISTED: usize = 20;

#[derive(Args)]
pub struct StatsArgs {
    /// Count rooms created on or after this day, YYYY-MM-DD in Korean time. All rooms when absent.
    #[arg(long, value_parser = parse_day)]
    since: Option<Date>,
}

fn kst() -> UtcOffset {
    UtcOffset::from_whole_seconds(9 * 60 * 60).unwrap_or(UtcOffset::UTC)
}

fn parse_day(raw: &str) -> Result<Date, String> {
    let bad = || format!("{raw:?} is not a day in the form YYYY-MM-DD");
    let mut parts = raw.split('-');
    let (Some(y), Some(m), Some(d), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad());
    };
    let y: i32 = y.parse().map_err(|_| bad())?;
    let m: u8 = m.parse().map_err(|_| bad())?;
    let d: u8 = d.parse().map_err(|_| bad())?;
    Date::from_calendar_date(y, Month::try_from(m).map_err(|_| bad())?, d).map_err(|_| bad())
}

fn start_of(day: Date) -> OffsetDateTime {
    day.with_time(Time::MIDNIGHT).assume_offset(kst())
}

fn ratio(numerator: u64, denominator: u64) -> f64 {
    match denominator {
        0 => 0.0,
        d => numerator as f64 / d as f64,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LevelCounts {
    pub created: u64,
    pub opened: u64,
    pub late: u64,
    pub expired: u64,
    pub pending: u64,
}

impl LevelCounts {
    pub fn settled(&self) -> u64 {
        self.created - self.pending
    }

    pub fn accept_rate(&self) -> f64 {
        ratio(self.opened, self.settled())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AuthFailCounts {
    pub cancelled: u64,
    pub timeout: u64,
    pub provider_error: u64,
    pub session_expired: u64,
}

impl AuthFailCounts {
    pub fn total(&self) -> u64 {
        self.cancelled + self.timeout + self.provider_error + self.session_expired
    }

    fn add_assign(&mut self, other: Self) {
        self.cancelled += other.cancelled;
        self.timeout += other.timeout;
        self.provider_error += other.provider_error;
        self.session_expired += other.session_expired;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerifiedStats {
    pub paid_verified: u64,
    pub refunded: u64,
    pub auth_started: u64,
    pub auth_completed: u64,
    pub auth_failed: AuthFailCounts,
    pub verified_opened: u64,
    pub reopened_24h: u64,
    pub hold_rooms: u64,
    pub disclosed_rooms: u64,
}

impl VerifiedStats {
    pub fn upgrade_rate(&self, free_created: u64) -> f64 {
        ratio(self.paid_verified, free_created)
    }

    pub fn auth_completion_rate(&self) -> f64 {
        ratio(self.auth_completed, self.auth_started)
    }

    pub fn report_reopen_rate(&self) -> f64 {
        ratio(self.reopened_24h, self.verified_opened)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    pub room_id: Uuid,
    pub base_level: BaseLevel,
    pub created: OffsetDateTime,
    pub first_submitted: bool,
    pub second: Option<OffsetDateTime>,
    pub expired: bool,
    pub same_client: Option<bool>,
    pub interest: bool,
    pub paid: bool,
    pub refunded: bool,
    pub auth_a: bool,
    pub auth_b: bool,
    pub auth_failed: AuthFailCounts,
    pub verified_opened: bool,
    pub reopened_24h: bool,
    pub held: bool,
    pub disclosed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Opened(Duration),
    Late,
    Expired,
    Pending { left: Duration },
}

pub fn classify(room: &Timeline, now: OffsetDateTime) -> Outcome {
    match room.second {
        Some(at) if at - room.created < ROOM_TTL => Outcome::Opened(at - room.created),
        Some(_) => Outcome::Late,
        None if room.expired || now - room.created >= ROOM_TTL => Outcome::Expired,
        None => Outcome::Pending {
            left: room.created + ROOM_TTL - now,
        },
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Funnel {
    pub created: u64,
    pub opened: u64,
    pub late: u64,
    pub expired: u64,
    pub pending_count: u64,
    pub pending: Vec<(Uuid, Duration)>,
    pub same_client: u64,
    pub same_client_unknown: u64,
    pub interest: u64,
    median_hours: f64,
    pub free: LevelCounts,
    pub verified: LevelCounts,
    pub phase1: VerifiedStats,
}

impl Funnel {
    pub fn summarize(rooms: impl IntoIterator<Item = Timeline>, now: OffsetDateTime) -> Self {
        let mut f = Funnel::default();
        let mut gaps = Vec::new();
        for room in rooms {
            f.created += 1;
            f.interest += u64::from(room.interest);
            let outcome = classify(&room, now);
            match outcome {
                Outcome::Opened(gap) => {
                    f.opened += 1;
                    gaps.push(gap);
                    f.same_client += u64::from(room.same_client == Some(true));
                    f.same_client_unknown += u64::from(room.same_client.is_none());
                }
                Outcome::Late => {
                    f.late += 1;
                }
                Outcome::Expired => {
                    f.expired += 1;
                }
                Outcome::Pending { left } => {
                    f.pending_count += 1;
                    f.pending.push((room.room_id, left));
                }
            }
            let level = match room.base_level {
                BaseLevel::SelfTyped => Some(&mut f.free),
                BaseLevel::Verified if room.paid => Some(&mut f.verified),
                BaseLevel::Verified => None,
            };
            if let Some(level) = level {
                level.created += 1;
                match outcome {
                    Outcome::Opened(_) => level.opened += 1,
                    Outcome::Late => level.late += 1,
                    Outcome::Expired => level.expired += 1,
                    Outcome::Pending { .. } => level.pending += 1,
                }
            }
            if room.base_level == BaseLevel::Verified {
                f.phase1.paid_verified += u64::from(room.paid);
                f.phase1.refunded += u64::from(room.refunded);
                f.phase1.auth_started += u64::from(room.auth_a) + u64::from(room.auth_b);
                f.phase1.auth_completed += u64::from(room.auth_a && room.first_submitted)
                    + u64::from(room.auth_b && room.second.is_some());
                f.phase1.auth_failed.add_assign(room.auth_failed);
                f.phase1.verified_opened += u64::from(room.verified_opened);
                f.phase1.reopened_24h += u64::from(room.verified_opened && room.reopened_24h);
                f.phase1.hold_rooms += u64::from(room.held);
                f.phase1.disclosed_rooms += u64::from(room.disclosed);
            }
        }
        gaps.sort_unstable();
        f.median_hours = median_of(&gaps);
        f.pending.sort_by_key(|(id, left)| (*left, *id));
        f
    }

    pub fn settled(&self) -> u64 {
        self.created - self.pending_count
    }

    pub fn accept_rate(&self) -> f64 {
        ratio(self.opened, self.settled())
    }

    pub fn accept_rate_other_client(&self) -> f64 {
        ratio(self.opened - self.same_client, self.settled())
    }

    pub fn median_hours(&self) -> f64 {
        self.median_hours
    }

    pub fn upgrade_rate(&self) -> f64 {
        self.phase1.upgrade_rate(self.free.created)
    }

    pub fn render(&self, since: Option<Date>) -> String {
        let mut out = String::new();
        let line = |out: &mut String, key: &str, value: String, note: String| {
            let _ = writeln!(out, "{key} {value}  {note}");
        };
        line(
            &mut out,
            "since",
            since.map_or_else(|| "all".to_owned(), |d| format!("{d} 00:00 +09:00")),
            "rooms created from then".to_owned(),
        );
        line(
            &mut out,
            "created",
            self.created.to_string(),
            "rooms created".to_owned(),
        );
        line(
            &mut out,
            "opened",
            self.opened.to_string(),
            "second partner submitted within 7 days".to_owned(),
        );
        line(
            &mut out,
            "late",
            self.late.to_string(),
            "second partner submitted after 7 days, not counted as joined".to_owned(),
        );
        line(
            &mut out,
            "expired",
            self.expired.to_string(),
            "7 days passed without a second partner".to_owned(),
        );
        line(
            &mut out,
            "pending",
            self.pending_count.to_string(),
            "still inside 7 days, left out of the rate".to_owned(),
        );
        line(
            &mut out,
            "accept_rate",
            format!("{:.2}", self.accept_rate()),
            format!("{} of {} settled rooms", self.opened, self.settled()),
        );
        line(
            &mut out,
            "same_client",
            self.same_client.to_string(),
            format!(
                "of {} opened rooms had both submits from one browser, or one address and user agent; an upper bound, since a couple on one network with the same phone and browser also counts",
                self.opened
            ),
        );
        line(
            &mut out,
            "same_client_unknown",
            self.same_client_unknown.to_string(),
            "opened rooms where a submit carried no client mark".to_owned(),
        );
        line(
            &mut out,
            "accept_rate_other_client",
            format!("{:.2}", self.accept_rate_other_client()),
            "the accept rate with those rooms counted as not joined".to_owned(),
        );
        line(
            &mut out,
            "median_hours",
            trim_hours(self.median_hours()),
            "from creation to the second submit, over opened rooms".to_owned(),
        );
        line(
            &mut out,
            "interest",
            self.interest.to_string(),
            "rooms that asked for the verified Clean Pass".to_owned(),
        );
        if self.pending_count > 0 {
            let _ = writeln!(out, "pending_rooms");
            for (id, left) in self.pending.iter().take(PENDING_LISTED) {
                let _ = writeln!(
                    out,
                    "  {id}  {}d {}h left",
                    left.whole_days(),
                    left.whole_hours() % 24
                );
            }
            if self.pending_count as usize > PENDING_LISTED {
                let _ = writeln!(
                    out,
                    "  and {} more",
                    self.pending_count as usize - PENDING_LISTED
                );
            }
        }
        line(
            &mut out,
            "accept_rate_free",
            format!("{:.2}", self.free.accept_rate()),
            format!(
                "{} of {} settled free rooms",
                self.free.opened,
                self.free.settled()
            ),
        );
        line(
            &mut out,
            "accept_rate_verified",
            format!("{:.2}", self.verified.accept_rate()),
            format!(
                "{} of {} settled verified rooms",
                self.verified.opened,
                self.verified.settled()
            ),
        );
        line(
            &mut out,
            "upgrade_rate",
            format!("{:.2}", self.upgrade_rate()),
            format!(
                "{} paid verified of {} free rooms, interest {}",
                self.phase1.paid_verified, self.free.created, self.interest
            ),
        );
        line(
            &mut out,
            "refunded",
            self.phase1.refunded.to_string(),
            "paid verified rooms refunded".to_owned(),
        );
        line(
            &mut out,
            "auth_completion",
            format!("{:.2}", self.phase1.auth_completion_rate()),
            format!(
                "{} of {} (room, partner) pairs completed after consent",
                self.phase1.auth_completed, self.phase1.auth_started
            ),
        );
        line(
            &mut out,
            "auth_failed",
            self.phase1.auth_failed.total().to_string(),
            format!(
                "cancelled {}, timeout {}, provider_error {}, session_expired {}",
                self.phase1.auth_failed.cancelled,
                self.phase1.auth_failed.timeout,
                self.phase1.auth_failed.provider_error,
                self.phase1.auth_failed.session_expired
            ),
        );
        line(
            &mut out,
            "report_reopen_rate",
            format!("{:.2}", self.phase1.report_reopen_rate()),
            format!(
                "{} of {} opened verified rooms refreshed at least 24h after opening",
                self.phase1.reopened_24h, self.phase1.verified_opened
            ),
        );
        line(
            &mut out,
            "hold_rooms",
            self.phase1.hold_rooms.to_string(),
            "verified rooms that entered Clean Pass hold".to_owned(),
        );
        line(
            &mut out,
            "disclosed_rooms",
            self.phase1.disclosed_rooms.to_string(),
            "held verified rooms with a disclosure".to_owned(),
        );
        out
    }
}

fn median_of(gaps: &[Duration]) -> f64 {
    let hours = |d: Duration| d.as_seconds_f64() / 3600.0;
    let n = gaps.len();
    match n {
        0 => 0.0,
        _ if n % 2 == 1 => hours(gaps[n / 2]),
        _ => (hours(gaps[n / 2 - 1]) + hours(gaps[n / 2])) / 2.0,
    }
}

fn trim_hours(hours: f64) -> String {
    let s = format!("{hours:.1}");
    s.strip_suffix(".0")
        .map_or_else(|| s.clone(), str::to_owned)
}

#[derive(FromRow)]
struct BaseCountsRow {
    created: i64,
    opened: i64,
    late: i64,
    expired: i64,
    pending_count: i64,
    same_client: i64,
    same_client_unknown: i64,
    interest: i64,
    free_created: i64,
    free_opened: i64,
    free_late: i64,
    free_expired: i64,
    free_pending: i64,
    verified_created: i64,
    verified_opened_within_ttl: i64,
    verified_late: i64,
    verified_expired: i64,
    verified_pending: i64,
}

#[derive(FromRow)]
struct PaymentCountsRow {
    paid_verified: i64,
    refunded: i64,
}

#[derive(FromRow)]
struct VerifiedEventCountsRow {
    cancelled: i64,
    timeout: i64,
    provider_error: i64,
    session_expired: i64,
    hold_rooms: i64,
    disclosed_rooms: i64,
}

#[derive(FromRow)]
struct AuthPairRow {
    started: i64,
    completed: i64,
}

/// Summarizes every room created in [since, until) as of `now`. Reads only `rooms.base_level`,
/// `rooms.created_at`, `room_events`, `payments.status`, and `interest`.
pub async fn load(
    pool: &PgPool,
    since: Option<OffsetDateTime>,
    until: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> Result<Funnel, sqlx::Error> {
    let base_fut = sqlx::query_as::<_, BaseCountsRow>(
        "SELECT
             count(*)::bigint AS created,
             count(*) FILTER (WHERE is_opened)::bigint AS opened,
             count(*) FILTER (WHERE is_late)::bigint AS late,
             count(*) FILTER (WHERE is_expired)::bigint AS expired,
             count(*) FILTER (WHERE is_pending)::bigint AS pending_count,
             count(*) FILTER (WHERE is_opened AND same_client IS TRUE)::bigint AS same_client,
             count(*) FILTER (WHERE is_opened AND same_client IS NULL)::bigint AS same_client_unknown,
             count(*) FILTER (WHERE has_interest)::bigint AS interest,
             count(*) FILTER (WHERE is_free)::bigint AS free_created,
             count(*) FILTER (WHERE is_free AND is_opened)::bigint AS free_opened,
             count(*) FILTER (WHERE is_free AND is_late)::bigint AS free_late,
             count(*) FILTER (WHERE is_free AND is_expired)::bigint AS free_expired,
             count(*) FILTER (WHERE is_free AND is_pending)::bigint AS free_pending,
             count(*) FILTER (WHERE is_verified_paid)::bigint AS verified_created,
             count(*) FILTER (WHERE is_verified_paid AND is_opened)::bigint AS verified_opened_within_ttl,
             count(*) FILTER (WHERE is_verified_paid AND is_late)::bigint AS verified_late,
             count(*) FILTER (WHERE is_verified_paid AND is_expired)::bigint AS verified_expired,
             count(*) FILTER (WHERE is_verified_paid AND is_pending)::bigint AS verified_pending
         FROM (
             SELECT
                 (r.base_level = 'SELF_TYPED') AS is_free,
                 (r.base_level = 'VERIFIED' AND (pe.room_id IS NOT NULL OR p_conf.room_id IS NOT NULL)) AS is_verified_paid,
                 s.same_client,
                 (i.room_id IS NOT NULL) AS has_interest,
                 (s.created_at IS NOT NULL AND (s.created_at - r.created_at) < interval '7 days') AS is_opened,
                 (s.created_at IS NOT NULL AND (s.created_at - r.created_at) >= interval '7 days') AS is_late,
                 (s.created_at IS NULL AND (x.room_id IS NOT NULL OR ($3 - r.created_at) >= interval '7 days')) AS is_expired,
                 (s.created_at IS NULL AND x.room_id IS NULL AND ($3 - r.created_at) < interval '7 days') AS is_pending
             FROM rooms r
             LEFT JOIN room_events s ON s.room_id = r.id AND s.event = 'SECOND_SUBMITTED'
             LEFT JOIN room_events x ON x.room_id = r.id AND x.event = 'TTL_EXPIRED'
             LEFT JOIN room_events pe ON pe.room_id = r.id AND pe.event = 'PAYMENT_CONFIRMED'
             LEFT JOIN payments p_conf ON p_conf.room_id = r.id AND p_conf.status = 'CONFIRMED'
             LEFT JOIN interest i ON i.room_id = r.id
             WHERE r.created_at >= coalesce($1, '-infinity'::timestamptz)
               AND r.created_at < coalesce($2, 'infinity'::timestamptz)
         ) t",
    )
    .bind(since)
    .bind(until)
    .bind(now)
    .fetch_one(pool);

    let median_fut = sqlx::query_scalar::<_, f64>(
        "SELECT coalesce(
             percentile_cont(0.5) WITHIN GROUP (
                 ORDER BY extract(epoch FROM (s.created_at - r.created_at)) / 3600.0
             ),
             0.0
         )::double precision
         FROM rooms r
         JOIN room_events s ON s.room_id = r.id AND s.event = 'SECOND_SUBMITTED'
         WHERE r.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND r.created_at < coalesce($2, 'infinity'::timestamptz)
           AND (s.created_at - r.created_at) < interval '7 days'",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let pending_fut = sqlx::query_as::<_, (Uuid, i64)>(
        "SELECT
             r.id,
             (extract(epoch FROM ((r.created_at + interval '7 days') - $3)) * 1000000)::bigint AS left_us
         FROM rooms r
         WHERE r.created_at > $3 - interval '7 days'
           AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND r.created_at < coalesce($2, 'infinity'::timestamptz)
           AND NOT EXISTS (
               SELECT 1 FROM room_events e
               WHERE e.room_id = r.id AND e.event IN ('SECOND_SUBMITTED', 'TTL_EXPIRED')
           )
         ORDER BY (r.created_at + interval '7 days') - $3 ASC, r.id ASC
         LIMIT $4",
    )
    .bind(since)
    .bind(until)
    .bind(now)
    .bind(PENDING_LISTED as i64)
    .fetch_all(pool);

    let pay_fut = sqlx::query_as::<_, PaymentCountsRow>(
        "SELECT
             count(*) FILTER (WHERE pe.room_id IS NOT NULL OR p_conf.room_id IS NOT NULL)::bigint AS paid_verified,
             count(*) FILTER (
                 WHERE re.room_id IS NOT NULL
                    OR (pe.room_id IS NOT NULL AND p_ref.room_id IS NOT NULL AND p_conf.room_id IS NULL)
             )::bigint AS refunded
         FROM rooms r
         LEFT JOIN room_events pe ON pe.room_id = r.id AND pe.event = 'PAYMENT_CONFIRMED'
         LEFT JOIN room_events re ON re.room_id = r.id AND re.event = 'REFUNDED'
         LEFT JOIN payments p_conf ON p_conf.room_id = r.id AND p_conf.status = 'CONFIRMED'
         LEFT JOIN (
             SELECT DISTINCT room_id FROM payments
             WHERE status = 'REFUNDED'
         ) p_ref ON p_ref.room_id = r.id
         WHERE r.base_level = 'VERIFIED'
           AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND r.created_at < coalesce($2, 'infinity'::timestamptz)",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let event_counts_fut = sqlx::query_as::<_, VerifiedEventCountsRow>(
        "SELECT
             count(*) FILTER (WHERE e.event = 'AUTH_FAILED' AND e.reason = 'cancelled')::bigint AS cancelled,
             count(*) FILTER (WHERE e.event = 'AUTH_FAILED' AND e.reason = 'timeout')::bigint AS timeout,
             count(*) FILTER (WHERE e.event = 'AUTH_FAILED' AND e.reason = 'provider_error')::bigint AS provider_error,
             count(*) FILTER (WHERE e.event = 'AUTH_FAILED' AND e.reason = 'session_expired')::bigint AS session_expired,
             count(DISTINCT e.room_id) FILTER (WHERE e.event = 'HOLD_REQUIRED')::bigint AS hold_rooms,
             count(DISTINCT e.room_id) FILTER (WHERE e.event = 'DISCLOSED')::bigint AS disclosed_rooms
         FROM room_events e
         JOIN rooms r ON r.id = e.room_id
         WHERE r.base_level = 'VERIFIED'
           AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND r.created_at < coalesce($2, 'infinity'::timestamptz)
           AND e.event IN ('AUTH_FAILED', 'HOLD_REQUIRED', 'DISCLOSED')",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let auth_a_fut = sqlx::query_as::<_, AuthPairRow>(
        "SELECT
             count(*)::bigint AS started,
             count(*) FILTER (WHERE f.room_id IS NOT NULL)::bigint AS completed
         FROM (
             SELECT DISTINCT e.room_id
             FROM room_events e
             JOIN rooms r ON r.id = e.room_id
             WHERE r.base_level = 'VERIFIED'
               AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
               AND r.created_at < coalesce($2, 'infinity'::timestamptz)
               AND e.event = 'AUTH_STARTED'
               AND e.partner = 'a'
         ) a
         LEFT JOIN (
             SELECT DISTINCT room_id FROM room_events
             WHERE event = 'FIRST_SUBMITTED'
         ) f ON f.room_id = a.room_id",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let auth_b_fut = sqlx::query_as::<_, AuthPairRow>(
        "SELECT
             count(*)::bigint AS started,
             count(*) FILTER (WHERE s.room_id IS NOT NULL)::bigint AS completed
         FROM (
             SELECT DISTINCT e.room_id
             FROM room_events e
             JOIN rooms r ON r.id = e.room_id
             WHERE r.base_level = 'VERIFIED'
               AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
               AND r.created_at < coalesce($2, 'infinity'::timestamptz)
               AND e.event = 'AUTH_STARTED'
               AND e.partner = 'b'
         ) b
         LEFT JOIN room_events s ON s.room_id = b.room_id AND s.event = 'SECOND_SUBMITTED'",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let verified_opened_fut = sqlx::query_scalar::<_, i64>(
        "SELECT count(*)::bigint
         FROM rooms r
         WHERE r.base_level = 'VERIFIED'
           AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND r.created_at < coalesce($2, 'infinity'::timestamptz)
           AND EXISTS (
               SELECT 1 FROM room_events e
               WHERE e.room_id = r.id
                 AND e.to_status = 'OPENED'
                 AND e.event <> 'REPORT_REFRESHED'
           )",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let reopened_24h_fut = sqlx::query_scalar::<_, i64>(
        "SELECT count(*)::bigint
         FROM (
             SELECT rf.room_id, max(rf.created_at) AS max_refresh_at
             FROM room_events rf
             JOIN rooms r ON r.id = rf.room_id
             WHERE rf.event = 'REPORT_REFRESHED'
               AND r.base_level = 'VERIFIED'
               AND r.created_at >= coalesce($1, '-infinity'::timestamptz)
               AND r.created_at < coalesce($2, 'infinity'::timestamptz)
             GROUP BY rf.room_id
         ) rfs
         WHERE rfs.max_refresh_at >= (
             SELECT min(op.created_at) + interval '24 hours'
             FROM room_events op
             WHERE op.room_id = rfs.room_id
               AND op.to_status = 'OPENED'
               AND op.event <> 'REPORT_REFRESHED'
         )",
    )
    .bind(since)
    .bind(until)
    .fetch_one(pool);

    let (
        base,
        median_hours,
        pending_rows,
        pay,
        event_counts,
        auth_a,
        auth_b,
        verified_opened,
        reopened_24h,
    ) = tokio::try_join!(
        base_fut,
        median_fut,
        pending_fut,
        pay_fut,
        event_counts_fut,
        auth_a_fut,
        auth_b_fut,
        verified_opened_fut,
        reopened_24h_fut
    )?;

    let pending = pending_rows
        .into_iter()
        .map(|(id, us)| (id, Duration::microseconds(us)))
        .collect();

    Ok(Funnel {
        created: base.created as u64,
        opened: base.opened as u64,
        late: base.late as u64,
        expired: base.expired as u64,
        pending_count: base.pending_count as u64,
        pending,
        same_client: base.same_client as u64,
        same_client_unknown: base.same_client_unknown as u64,
        interest: base.interest as u64,
        median_hours,
        free: LevelCounts {
            created: base.free_created as u64,
            opened: base.free_opened as u64,
            late: base.free_late as u64,
            expired: base.free_expired as u64,
            pending: base.free_pending as u64,
        },
        verified: LevelCounts {
            created: base.verified_created as u64,
            opened: base.verified_opened_within_ttl as u64,
            late: base.verified_late as u64,
            expired: base.verified_expired as u64,
            pending: base.verified_pending as u64,
        },
        phase1: VerifiedStats {
            paid_verified: pay.paid_verified as u64,
            refunded: pay.refunded as u64,
            auth_started: (auth_a.started + auth_b.started) as u64,
            auth_completed: (auth_a.completed + auth_b.completed) as u64,
            auth_failed: AuthFailCounts {
                cancelled: event_counts.cancelled as u64,
                timeout: event_counts.timeout as u64,
                provider_error: event_counts.provider_error as u64,
                session_expired: event_counts.session_expired as u64,
            },
            verified_opened: verified_opened as u64,
            reopened_24h: reopened_24h as u64,
            hold_rooms: event_counts.hold_rooms as u64,
            disclosed_rooms: event_counts.disclosed_rooms as u64,
        },
    })
}

pub async fn run(config: &Config, args: StatsArgs) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&config.database_url)
        .await?;
    let funnel = load(
        &pool,
        args.since.map(start_of),
        None,
        OffsetDateTime::now_utc(),
    )
    .await?;
    print!("{}", funnel.render(args.since));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hours(h: f64) -> Duration {
        Duration::seconds_f64(h * 3600.0)
    }

    const NOW: OffsetDateTime = time::macros::datetime!(2001-03-20 12:00 UTC);

    fn room(created_ago_h: i64, second_after_h: Option<f64>, expired: bool) -> Timeline {
        let created = NOW - Duration::hours(created_ago_h);
        Timeline {
            room_id: Uuid::new_v4(),
            base_level: BaseLevel::SelfTyped,
            created,
            first_submitted: true,
            second: second_after_h.map(|h| created + hours(h)),
            expired,
            same_client: None,
            interest: false,
            paid: false,
            refunded: false,
            auth_a: false,
            auth_b: false,
            auth_failed: AuthFailCounts::default(),
            verified_opened: false,
            reopened_24h: false,
            held: false,
            disclosed: false,
        }
    }

    #[test]
    fn seven_days_is_the_edge() {
        let just_in = Timeline {
            second: Some(NOW - Duration::days(10) + ROOM_TTL - Duration::seconds(1)),
            ..room(240, None, false)
        };
        let on_the_edge = Timeline {
            second: Some(NOW - Duration::days(10) + ROOM_TTL),
            ..room(240, None, false)
        };
        assert!(matches!(classify(&just_in, NOW), Outcome::Opened(_)));
        assert_eq!(classify(&on_the_edge, NOW), Outcome::Late);
        assert_eq!(classify(&room(168, None, false), NOW), Outcome::Expired);
        assert_eq!(
            classify(&room(48, None, false), NOW),
            Outcome::Pending {
                left: Duration::days(5)
            }
        );
    }

    #[test]
    fn the_rate_leaves_pending_rooms_out() {
        let f = Funnel::summarize(
            [
                room(200, Some(1.0), false),
                room(200, Some(5.0), false),
                room(200, None, true),
                room(48, None, false),
            ],
            NOW,
        );
        assert_eq!((f.created, f.opened, f.expired, f.settled()), (4, 2, 1, 3));
        assert_eq!(format!("{:.2}", f.accept_rate()), "0.67");
        assert_eq!(f.pending.len(), 1);
        assert_eq!(f.pending_count, 1);
    }

    #[test]
    fn the_median_of_1_5_30_hours_is_5() {
        let f = Funnel::summarize(
            [
                room(100, Some(30.0), false),
                room(100, Some(1.0), false),
                room(100, Some(5.0), false),
            ],
            NOW,
        );
        assert_eq!(trim_hours(f.median_hours()), "5");
        let even = Funnel::summarize(
            [room(100, Some(1.0), false), room(100, Some(2.0), false)],
            NOW,
        );
        assert_eq!(trim_hours(even.median_hours()), "1.5");
    }

    #[test]
    fn nothing_prints_zeros() {
        let out = Funnel::summarize([], NOW).render(None);
        for line in [
            "created 0",
            "opened 0",
            "pending 0",
            "accept_rate 0.00",
            "same_client 0",
            "median_hours 0",
            "interest 0",
            "accept_rate_free 0.00",
            "accept_rate_verified 0.00",
            "upgrade_rate 0.00",
            "refunded 0",
            "auth_completion 0.00",
            "auth_failed 0  cancelled 0, timeout 0, provider_error 0, session_expired 0",
            "report_reopen_rate 0.00",
            "hold_rooms 0",
            "disclosed_rooms 0",
        ] {
            assert!(out.contains(line), "{line} missing from\n{out}");
        }
        assert!(!out.contains("NaN"));
        assert!(!out.contains("inf"));
    }

    #[test]
    fn verified_rates_and_counts_render_cleanly() {
        let verified_paid = |second_h: Option<f64>| Timeline {
            base_level: BaseLevel::Verified,
            paid: true,
            auth_a: true,
            auth_b: second_h.is_some(),
            verified_opened: second_h.is_some(),
            ..room(100, second_h, second_h.is_none())
        };
        let mut r1 = verified_paid(Some(2.0));
        r1.reopened_24h = true;
        r1.auth_failed.cancelled = 2;
        let mut r2 = verified_paid(Some(4.0));
        r2.held = true;
        r2.disclosed = true;
        let unpaid_expired = Timeline {
            base_level: BaseLevel::Verified,
            first_submitted: false,
            ..room(200, None, true)
        };
        let f = Funnel::summarize(
            [
                room(100, Some(1.0), false),
                room(100, Some(2.0), false),
                room(100, None, true),
                r1,
                r2,
                unpaid_expired,
            ],
            NOW,
        );
        let out = f.render(None);
        assert!(
            out.contains("accept_rate_free 0.67  2 of 3 settled free rooms"),
            "{out}"
        );
        assert!(
            out.contains("accept_rate_verified 1.00  2 of 2 settled verified rooms"),
            "{out}"
        );
        assert!(
            out.contains("upgrade_rate 0.67  2 paid verified of 3 free rooms, interest 0"),
            "{out}"
        );
        assert!(
            out.contains("auth_completion 1.00  4 of 4 (room, partner) pairs"),
            "{out}"
        );
        assert!(
            out.contains(
                "auth_failed 2  cancelled 2, timeout 0, provider_error 0, session_expired 0"
            ),
            "{out}"
        );
        assert!(
            out.contains("report_reopen_rate 0.50  1 of 2 opened verified rooms"),
            "{out}"
        );
        assert!(out.contains("hold_rooms 1"), "{out}");
        assert!(out.contains("disclosed_rooms 1"), "{out}");
    }

    #[test]
    fn days_parse_as_korean_midnight() {
        let day = parse_day("2026-12-01").unwrap();
        assert_eq!(start_of(day), time::macros::datetime!(2026-11-30 15:00 UTC));
        assert!(parse_day("2026-13-01").is_err());
        assert!(parse_day("2026-12").is_err());
        assert!(parse_day("2026-12-01-1").is_err());
    }
}
