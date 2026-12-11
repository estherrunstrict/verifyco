//! `verify stats`: the invite funnel, read from room_events, and Clean Pass interest.
//!
//! A room is settled once its partner joined or its 7 days ran out. The accept rate counts only
//! settled rooms, so a room created this morning is not counted as a partner who never came.

use std::fmt::Write;

use clap::Args;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};
use uuid::Uuid;

use crate::config::Config;
use crate::rooms::state::ROOM_TTL;

/// How many pending rooms the output lists by id.
const PENDING_LISTED: usize = 20;
/// Rooms per insert when seeding.
const SEED_BATCH: usize = 20_000;

#[derive(Args)]
pub struct StatsArgs {
    /// Count rooms created on or after this day, YYYY-MM-DD in Korean time. All rooms when absent.
    #[arg(long, value_parser = parse_day)]
    since: Option<Date>,
}

/// Dates on the command line are days in Korea, where the operator reads them.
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

/// The start of `day` in Korea.
fn start_of(day: Date) -> OffsetDateTime {
    day.with_time(Time::MIDNIGHT).assume_offset(kst())
}

/// One room as room_events and interest record it. It holds times and flags, never an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    pub room_id: Uuid,
    pub created: OffsetDateTime,
    pub second: Option<OffsetDateTime>,
    pub expired: bool,
    pub same_client: Option<bool>,
    pub interest: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The second partner submitted within 7 days, this long after creation.
    Opened(Duration),
    /// The second partner submitted, but 7 days or more after creation.
    Late,
    /// The room closed, or its 7 days ran out, without a second partner.
    Expired,
    /// Still inside its 7 days, with this much time left.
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Funnel {
    pub created: u64,
    pub opened: u64,
    pub late: u64,
    pub expired: u64,
    pub pending: Vec<(Uuid, Duration)>,
    /// Opened rooms whose two submits came from one client.
    pub same_client: u64,
    pub interest: u64,
    /// Creation to second submit, for opened rooms.
    gaps: Vec<Duration>,
}

impl Funnel {
    pub fn summarize(rooms: impl IntoIterator<Item = Timeline>, now: OffsetDateTime) -> Self {
        let mut f = Funnel::default();
        for room in rooms {
            f.created += 1;
            f.interest += u64::from(room.interest);
            match classify(&room, now) {
                Outcome::Opened(gap) => {
                    f.opened += 1;
                    f.gaps.push(gap);
                    f.same_client += u64::from(room.same_client == Some(true));
                }
                Outcome::Late => f.late += 1,
                Outcome::Expired => f.expired += 1,
                Outcome::Pending { left } => f.pending.push((room.room_id, left)),
            }
        }
        f.gaps.sort_unstable();
        f.pending.sort_by_key(|(id, left)| (*left, *id));
        f
    }

    /// Rooms whose outcome is known: every room but the pending ones.
    pub fn settled(&self) -> u64 {
        self.created - self.pending.len() as u64
    }

    fn rate(&self, accepted: u64) -> f64 {
        match self.settled() {
            0 => 0.0,
            settled => accepted as f64 / settled as f64,
        }
    }

    pub fn accept_rate(&self) -> f64 {
        self.rate(self.opened)
    }

    /// The accept rate with same-client rooms counted as not joined.
    pub fn accept_rate_other_client(&self) -> f64 {
        self.rate(self.opened - self.same_client)
    }

    /// The median hours from creation to the second submit over opened rooms, 0 when none opened.
    pub fn median_hours(&self) -> f64 {
        let hours = |d: Duration| d.as_seconds_f64() / 3600.0;
        let n = self.gaps.len();
        match n {
            0 => 0.0,
            _ if n % 2 == 1 => hours(self.gaps[n / 2]),
            _ => (hours(self.gaps[n / 2 - 1]) + hours(self.gaps[n / 2])) / 2.0,
        }
    }

    pub fn render(&self, since: Option<Date>) -> String {
        let mut out = String::new();
        let mut line = |key: &str, value: String, note: String| {
            let _ = writeln!(out, "{key} {value}  {note}");
        };
        line(
            "since",
            since.map_or_else(|| "all".to_owned(), |d| format!("{d} 00:00 +09:00")),
            "rooms created from then".to_owned(),
        );
        line(
            "created",
            self.created.to_string(),
            "rooms created".to_owned(),
        );
        line(
            "opened",
            self.opened.to_string(),
            "second partner submitted within 7 days".to_owned(),
        );
        line(
            "late",
            self.late.to_string(),
            "second partner submitted after 7 days, not counted as joined".to_owned(),
        );
        line(
            "expired",
            self.expired.to_string(),
            "7 days passed without a second partner".to_owned(),
        );
        line(
            "pending",
            self.pending.len().to_string(),
            "still inside 7 days, left out of the rate".to_owned(),
        );
        line(
            "accept_rate",
            format!("{:.2}", self.accept_rate()),
            format!("{} of {} settled rooms", self.opened, self.settled()),
        );
        line(
            "same_client",
            self.same_client.to_string(),
            format!(
                "of {} opened rooms had both submits from one browser, or one address and user agent",
                self.opened
            ),
        );
        line(
            "accept_rate_other_client",
            format!("{:.2}", self.accept_rate_other_client()),
            "the accept rate with those rooms counted as not joined".to_owned(),
        );
        line(
            "median_hours",
            trim_hours(self.median_hours()),
            "from creation to the second submit, over opened rooms".to_owned(),
        );
        line(
            "interest",
            self.interest.to_string(),
            "rooms that asked for the verified Clean Pass".to_owned(),
        );
        if !self.pending.is_empty() {
            let _ = writeln!(out, "pending_rooms");
            for (id, left) in self.pending.iter().take(PENDING_LISTED) {
                let _ = writeln!(
                    out,
                    "  {id}  {}d {}h left",
                    left.whole_days(),
                    left.whole_hours() % 24
                );
            }
            if self.pending.len() > PENDING_LISTED {
                let _ = writeln!(out, "  and {} more", self.pending.len() - PENDING_LISTED);
            }
        }
        out
    }
}

/// Hours to one decimal, without a trailing ".0".
fn trim_hours(hours: f64) -> String {
    let s = format!("{hours:.1}");
    s.strip_suffix(".0")
        .map_or_else(|| s.clone(), str::to_owned)
}

/// Every room created in [since, until), as its events and interest row record it. Reads only
/// room_events and interest.
pub async fn load(
    pool: &PgPool,
    since: Option<OffsetDateTime>,
    until: Option<OffsetDateTime>,
) -> Result<Vec<Timeline>, sqlx::Error> {
    type Row = (
        Uuid,
        OffsetDateTime,
        Option<OffsetDateTime>,
        Option<bool>,
        bool,
        bool,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.room_id, c.created_at, s.created_at, s.same_client,
                x.room_id IS NOT NULL, i.room_id IS NOT NULL
         FROM room_events c
         LEFT JOIN room_events s ON s.room_id = c.room_id AND s.event = 'SECOND_SUBMITTED'
         LEFT JOIN room_events x ON x.room_id = c.room_id AND x.event = 'TTL_EXPIRED'
         LEFT JOIN interest i ON i.room_id = c.room_id
         WHERE c.event = 'ROOM_CREATED'
           AND c.created_at >= coalesce($1, '-infinity'::timestamptz)
           AND c.created_at < coalesce($2, 'infinity'::timestamptz)",
    )
    .bind(since)
    .bind(until)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(room_id, created, second, same_client, expired, interest)| Timeline {
                room_id,
                created,
                second,
                expired,
                same_client,
                interest,
            },
        )
        .collect())
}

pub async fn run(config: &Config, args: StatsArgs) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&config.database_url)
        .await?;
    let rooms = load(&pool, args.since.map(start_of), None).await?;
    let funnel = Funnel::summarize(rooms, OffsetDateTime::now_utc());
    print!("{}", funnel.render(args.since));
    Ok(())
}

// ---- seeding ----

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
        let outcome_given = self.opened_after_hours.is_some() || self.waiting || self.expired;
        if !outcome_given {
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
/// Use only on a test database: stats cannot tell a seeded room from a real one.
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

/// `verify room seed`: adds rooms with events for the funnel lanes and the perf probe.
pub async fn seed(pool: &PgPool, args: &SeedArgs) -> Result<(), Box<dyn std::error::Error>> {
    let rooms = args.rooms(OffsetDateTime::now_utc())?;
    let ids = insert_seed(pool, &rooms).await?;
    println!("seeded {} rooms", ids.len());
    for id in ids.iter().take(PENDING_LISTED) {
        println!("  {id}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = time::macros::datetime!(2001-03-20 12:00 UTC);

    fn room(created_ago_h: i64, second_after_h: Option<f64>, expired: bool) -> Timeline {
        let created = NOW - Duration::hours(created_ago_h);
        Timeline {
            room_id: Uuid::new_v4(),
            created,
            second: second_after_h.map(|h| created + hours(h)),
            expired,
            same_client: None,
            interest: false,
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
        ] {
            assert!(out.contains(line), "{line} missing from\n{out}");
        }
        assert!(!out.contains("NaN"));
    }

    #[test]
    fn days_parse_as_korean_midnight() {
        let day = parse_day("2026-12-01").unwrap();
        assert_eq!(start_of(day), time::macros::datetime!(2026-11-30 15:00 UTC));
        assert!(parse_day("2026-13-01").is_err());
        assert!(parse_day("2026-12").is_err());
        assert!(parse_day("2026-12-01-1").is_err());
    }

    #[test]
    fn seed_arguments_are_checked() {
        let args =
            |created: Option<f64>, opened: Option<f64>, waiting: bool, expired: bool| SeedArgs {
                count: 2,
                created_hours_ago: created,
                opened_after_hours: opened,
                waiting,
                expired,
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
