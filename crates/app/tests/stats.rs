//! The funnel over real Postgres. Needs DATABASE_URL.
//!
//! Each test seeds rooms into its own month of 2001 and reads only that month, so tests that share
//! the database do not see each other's rooms. Its waiting rooms are long past their time, so a
//! test that runs `RoomStore::expire_due` on the shared database would expire them mid-test.
//! Those tests use their own `#[sqlx::test]` database.

use std::time::Duration as StdDuration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use verify::cli::seed::{SeedRoom, insert_seed};
use verify::cli::stats::{Funnel, load};

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a running Postgres");
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(StdDuration::from_secs(5))
        .connect(&url)
        .await
        .unwrap();
    verify::migrate(&pool).await.unwrap();
    pool
}

/// Seeds `rooms` after clearing the month that starts at `month`, then reads the funnel as
/// of `now`.
async fn funnel(
    pool: &PgPool,
    month: OffsetDateTime,
    rooms: &[SeedRoom],
    now: OffsetDateTime,
) -> (Funnel, Vec<Uuid>) {
    let until = month + Duration::days(31);
    sqlx::query(
        "DELETE FROM rooms WHERE id IN (SELECT room_id FROM room_events
         WHERE event = 'ROOM_CREATED' AND created_at >= $1 AND created_at < $2)",
    )
    .bind(month)
    .bind(until)
    .execute(pool)
    .await
    .unwrap();
    let ids = insert_seed(pool, rooms).await.unwrap();
    let timelines = load(pool, Some(month), Some(until)).await.unwrap();
    (Funnel::summarize(timelines, now), ids)
}

fn opened(created: OffsetDateTime, hours: i64) -> SeedRoom {
    SeedRoom {
        created,
        second_after: Some(Duration::hours(hours)),
        expired: false,
    }
}

fn waiting(created: OffsetDateTime) -> SeedRoom {
    SeedRoom {
        created,
        second_after: None,
        expired: false,
    }
}

fn expired(created: OffsetDateTime) -> SeedRoom {
    SeedRoom {
        created,
        second_after: None,
        expired: true,
    }
}

#[tokio::test]
async fn counts_and_rate_on_seeded_events() {
    let pool = pool().await;
    let month = datetime!(2001-03-01 00:00 UTC);
    let now = datetime!(2001-03-20 12:00 UTC);
    let day = |d: i64| month + Duration::days(d);
    let (f, ids) = funnel(
        &pool,
        month,
        &[
            opened(day(1), 1),
            opened(day(1), 5),
            opened(day(1), 30),
            // Opened after 8 days: settled, not joined.
            opened(day(1), 8 * 24),
            expired(day(2)),
            // Past its 7 days, and no sweep has expired it yet.
            waiting(day(5)),
            // Created 2 days before now: pending.
            waiting(now - Duration::days(2)),
        ],
        now,
    )
    .await;
    assert_eq!(
        (f.created, f.opened, f.late, f.expired, f.pending.len()),
        (7, 3, 1, 2, 1)
    );
    assert_eq!(f.settled(), 6);
    assert_eq!(format!("{:.2}", f.accept_rate()), "0.50");
    assert_eq!(f.median_hours(), 5.0);
    assert_eq!(f.pending[0].0, ids[6]);
    let out = f.render(None);
    assert!(
        out.contains("accept_rate 0.50  3 of 6 settled rooms"),
        "{out}"
    );
    assert!(out.contains("pending 1"), "{out}");
    assert!(out.contains(&format!("  {}  5d 0h left", ids[6])), "{out}");

    // One opened room had both submits from one client, and one room asked for the Clean Pass.
    sqlx::query("UPDATE room_events SET same_client = true WHERE room_id = $1 AND event = 'SECOND_SUBMITTED'")
        .bind(ids[0])
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO interest (room_id) VALUES ($1)")
        .bind(ids[1])
        .execute(&pool)
        .await
        .unwrap();
    let f = Funnel::summarize(
        load(&pool, Some(month), Some(month + Duration::days(31)))
            .await
            .unwrap(),
        now,
    );
    assert_eq!((f.same_client, f.interest), (1, 1));
    assert_eq!(format!("{:.2}", f.accept_rate_other_client()), "0.33");
    let out = f.render(None);
    assert!(out.contains("same_client 1  of 3 opened rooms"), "{out}");
}

/// The plan's "You see": three rooms, two opened, and the third settled without a partner.
#[tokio::test]
async fn three_rooms_two_opened_is_0_67() {
    let pool = pool().await;
    let month = datetime!(2001-04-01 00:00 UTC);
    let now = datetime!(2001-04-25 00:00 UTC);
    let (f, _) = funnel(
        &pool,
        month,
        &[
            opened(month, 2),
            opened(month, 3),
            expired(month + Duration::hours(1)),
        ],
        now,
    )
    .await;
    let out = f.render(None);
    for line in ["created 3", "opened 2", "accept_rate 0.67"] {
        assert!(out.contains(line), "{line} missing from\n{out}");
    }
}

#[tokio::test]
async fn an_empty_window_prints_zeros() {
    let pool = pool().await;
    let month = datetime!(2001-05-01 00:00 UTC);
    let (f, _) = funnel(&pool, month, &[], month + Duration::days(40)).await;
    assert_eq!(f, Funnel::default());
    let out = f.render(None);
    assert!(out.contains("accept_rate 0.00"), "{out}");
    assert!(out.contains("median_hours 0"), "{out}");
}

#[tokio::test]
async fn a_future_since_sees_nothing() {
    let pool = pool().await;
    let since = OffsetDateTime::now_utc() + Duration::days(365);
    let rooms = load(&pool, Some(since), None).await.unwrap();
    assert!(rooms.is_empty());
}
