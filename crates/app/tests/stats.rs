use sqlx::PgPool;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use verify::cli::seed::{
    SeedRoom, VerifiedSeedKind, VerifiedSeedRoom, insert_seed, insert_verified_seed,
};
use verify::cli::stats::{Funnel, load};

const VERIFIED_CHECKS: &[&str] = &["national_tax", "local_tax", "health_insurance"];
const TEST_PRICE_WON: i64 = 9_900;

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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn counts_and_rate_on_seeded_events(pool: PgPool) {
    let base = datetime!(2001-03-01 00:00 UTC);
    let now = datetime!(2001-03-20 12:00 UTC);
    let day = |d: i64| base + Duration::days(d);
    let ids = insert_seed(
        &pool,
        &[
            opened(day(1), 1),
            opened(day(1), 5),
            opened(day(1), 30),
            opened(day(1), 8 * 24),
            expired(day(2)),
            waiting(day(5)),
            waiting(now - Duration::days(2)),
        ],
    )
    .await
    .unwrap();
    let f = load(&pool, None, None, now).await.unwrap();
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

    sqlx::query(
        "UPDATE room_events SET same_client = true WHERE room_id = $1 AND event = 'SECOND_SUBMITTED'",
    )
    .bind(ids[0])
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO interest (room_id) VALUES ($1)")
        .bind(ids[1])
        .execute(&pool)
        .await
        .unwrap();
    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!((f.same_client, f.interest), (1, 1));
    assert_eq!(format!("{:.2}", f.accept_rate_other_client()), "0.33");
    let out = f.render(None);
    assert!(out.contains("same_client 1  of 3 opened rooms"), "{out}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn three_rooms_two_opened_is_0_67(pool: PgPool) {
    let base = datetime!(2001-04-01 00:00 UTC);
    let now = datetime!(2001-04-25 00:00 UTC);
    insert_seed(
        &pool,
        &[
            opened(base, 2),
            opened(base, 3),
            expired(base + Duration::hours(1)),
        ],
    )
    .await
    .unwrap();
    let f = load(&pool, None, None, now).await.unwrap();
    let out = f.render(None);
    for line in ["created 3", "opened 2", "accept_rate 0.67"] {
        assert!(out.contains(line), "{line} missing from\n{out}");
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn an_empty_database_prints_zeros(pool: PgPool) {
    let now = datetime!(2001-05-20 00:00 UTC);
    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!(f, Funnel::default());
    let out = f.render(None);
    for expected in [
        "accept_rate 0.00",
        "median_hours 0",
        "accept_rate_free 0.00",
        "accept_rate_verified 0.00",
        "upgrade_rate 0.00",
        "refunded 0",
        "auth_completion 0.00  0 of 0",
        "auth_failed 0  cancelled 0, timeout 0, provider_error 0, session_expired 0",
        "report_reopen_rate 0.00  0 of 0",
        "hold_rooms 0",
        "disclosed_rooms 0",
    ] {
        assert!(out.contains(expected), "{expected} missing from\n{out}");
    }
    assert!(!out.contains("NaN"));
    assert!(!out.contains("inf"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_future_since_sees_nothing(pool: PgPool) {
    let now = OffsetDateTime::now_utc();
    let free_ids = insert_seed(&pool, &[opened(now - Duration::hours(10), 2)])
        .await
        .unwrap();
    sqlx::query("INSERT INTO interest (room_id) VALUES ($1)")
        .bind(free_ids[0])
        .execute(&pool)
        .await
        .unwrap();
    insert_verified_seed(
        &pool,
        &[
            VerifiedSeedRoom {
                created: now - Duration::hours(40),
                kind: VerifiedSeedKind::HeldDisclosed {
                    second_after: Duration::hours(2),
                    disclose_after_hold: Duration::hours(1),
                    refresh_after_open: Some(Duration::hours(25)),
                },
            },
            VerifiedSeedRoom {
                created: now - Duration::days(10),
                kind: VerifiedSeedKind::WaitingForB {
                    b_fail: Some("timeout"),
                    expired: true,
                },
            },
        ],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();
    let since = now + Duration::days(365);
    let f = load(&pool, Some(since), None, now).await.unwrap();
    assert_eq!(f, Funnel::default());
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn upgrade_rate_and_per_level_accept_rates(pool: PgPool) {
    let base = datetime!(2001-06-01 00:00 UTC);
    let now = datetime!(2001-06-25 00:00 UTC);

    let free_ids = insert_seed(
        &pool,
        &[
            opened(base + Duration::hours(1), 2),
            expired(base + Duration::hours(2)),
            expired(base + Duration::hours(3)),
        ],
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO interest (room_id) VALUES ($1)")
        .bind(free_ids[0])
        .execute(&pool)
        .await
        .unwrap();

    insert_verified_seed(
        &pool,
        &[
            VerifiedSeedRoom {
                created: base + Duration::hours(4),
                kind: VerifiedSeedKind::Opened {
                    second_after: Duration::hours(3),
                    a_cancel_retries: 0,
                    refresh_after_open: None,
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(5),
                kind: VerifiedSeedKind::WaitingForB {
                    b_fail: None,
                    expired: true,
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(6),
                kind: VerifiedSeedKind::Unpaid { expired: true },
            },
        ],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();

    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!(f.free.created, 3);
    assert_eq!(f.free.opened, 1);
    assert_eq!(f.verified.created, 2);
    assert_eq!(f.verified.opened, 1);
    assert_eq!(f.verified.settled(), 2);
    assert_eq!(f.phase1.paid_verified, 2);
    assert_eq!(f.phase1.refunded, 1);
    assert_eq!(f.interest, 1);

    let out = f.render(None);
    assert!(
        out.contains("accept_rate_free 0.33  1 of 3 settled free rooms"),
        "{out}"
    );
    assert!(
        out.contains("accept_rate_verified 0.50  1 of 2 settled verified rooms"),
        "{out}"
    );
    assert!(
        out.contains("upgrade_rate 0.67  2 paid verified of 3 free rooms, interest 1"),
        "{out}"
    );
    assert!(out.contains("refunded 1"), "{out}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn rejected_late_and_duplicate_payments_do_not_inflate_paid_or_refunded(pool: PgPool) {
    let base = datetime!(2001-06-15 00:00 UTC);
    let now = datetime!(2001-07-05 00:00 UTC);

    let unpaid_ids = insert_verified_seed(
        &pool,
        &[VerifiedSeedRoom {
            created: base + Duration::hours(1),
            kind: VerifiedSeedKind::Unpaid { expired: true },
        }],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO payments (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at, refunded_at)
         VALUES ($1, $2, 'fake', $3, $4, 'REFUNDED', $5, $5, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(unpaid_ids[0])
    .bind(format!("late-rejected-{}", unpaid_ids[0]))
    .bind(TEST_PRICE_WON)
    .bind(base + Duration::days(8))
    .execute(&pool)
    .await
    .unwrap();

    let after_late = load(&pool, None, None, now).await.unwrap();
    assert_eq!(after_late.phase1.paid_verified, 0);
    assert_eq!(after_late.phase1.refunded, 0);
    assert_eq!(after_late.verified.created, 0);
    assert_eq!(after_late.verified.settled(), 0);
    let after_late_out = after_late.render(None);
    assert!(
        after_late_out.contains("accept_rate_verified 0.00  0 of 0 settled verified rooms"),
        "{after_late_out}"
    );
    assert!(after_late_out.contains("refunded 0"), "{after_late_out}");

    let opened_ids = insert_verified_seed(
        &pool,
        &[VerifiedSeedRoom {
            created: base + Duration::hours(2),
            kind: VerifiedSeedKind::Opened {
                second_after: Duration::hours(3),
                a_cancel_retries: 0,
                refresh_after_open: None,
            },
        }],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO payments (id, room_id, provider, payment_key, amount_won, status, created_at, updated_at, refunded_at)
         VALUES ($1, $2, 'fake', $3, $4, 'REFUNDED', $5, $5, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(opened_ids[0])
    .bind(format!("dup-rejected-{}", opened_ids[0]))
    .bind(TEST_PRICE_WON)
    .bind(base + Duration::hours(3))
    .execute(&pool)
    .await
    .unwrap();

    let after_dup = load(&pool, None, None, now).await.unwrap();
    assert_eq!(after_dup.phase1.paid_verified, 1);
    assert_eq!(after_dup.phase1.refunded, 0);
    assert_eq!(after_dup.verified.created, 1);
    assert_eq!(after_dup.verified.opened, 1);
    assert_eq!(after_dup.verified.settled(), 1);
    let after_dup_out = after_dup.render(None);
    assert!(
        after_dup_out.contains("accept_rate_verified 1.00  1 of 1 settled verified rooms"),
        "{after_dup_out}"
    );
    assert!(after_dup_out.contains("refunded 0"), "{after_dup_out}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn auth_retries_do_not_inflate_pairs_and_reasons_count(pool: PgPool) {
    let base = datetime!(2001-07-01 00:00 UTC);
    let now = datetime!(2001-07-25 00:00 UTC);

    let room_ids = insert_verified_seed(
        &pool,
        &[VerifiedSeedRoom {
            created: base + Duration::hours(1),
            kind: VerifiedSeedKind::WaitingForB {
                b_fail: None,
                expired: false,
            },
        }],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();
    let retry_room = room_ids[0];
    for i in 1..=2 {
        let t = base + Duration::minutes(i);
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, partner, created_at)
             VALUES ($1, 'AUTH_STARTED', 'CREATED', 'CREATED', 'a', $2)",
        )
        .bind(retry_room)
        .bind(t)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, partner, reason, created_at)
             VALUES ($1, 'AUTH_FAILED', 'CREATED', 'CREATED', 'a', 'cancelled', $2)",
        )
        .bind(retry_room)
        .bind(t)
        .execute(&pool)
        .await
        .unwrap();
    }

    let retry_only = load(&pool, None, None, now).await.unwrap();
    let retry_out = retry_only.render(None);
    assert!(
        retry_out.contains("auth_completion 1.00  1 of 1 (room, partner) pairs"),
        "{retry_out}"
    );
    assert!(
        retry_out
            .contains("auth_failed 2  cancelled 2, timeout 0, provider_error 0, session_expired 0"),
        "{retry_out}"
    );

    insert_verified_seed(
        &pool,
        &[
            VerifiedSeedRoom {
                created: base + Duration::hours(2),
                kind: VerifiedSeedKind::WaitingForB {
                    b_fail: Some("timeout"),
                    expired: true,
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(3),
                kind: VerifiedSeedKind::WaitingForB {
                    b_fail: Some("provider_error"),
                    expired: true,
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(4),
                kind: VerifiedSeedKind::WaitingForB {
                    b_fail: Some("session_expired"),
                    expired: true,
                },
            },
        ],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();

    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!(f.phase1.auth_started, 7);
    assert_eq!(f.phase1.auth_completed, 4);
    let out = f.render(None);
    assert!(
        out.contains("auth_completion 0.57  4 of 7 (room, partner) pairs"),
        "{out}"
    );
    assert!(
        out.contains("auth_failed 5  cancelled 2, timeout 1, provider_error 1, session_expired 1"),
        "{out}"
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn report_reopen_counts_only_refreshes_at_least_24h_after_open(pool: PgPool) {
    let base = datetime!(2001-08-01 00:00 UTC);
    let now = datetime!(2001-08-25 00:00 UTC);

    insert_verified_seed(
        &pool,
        &[
            VerifiedSeedRoom {
                created: base + Duration::hours(1),
                kind: VerifiedSeedKind::Opened {
                    second_after: Duration::hours(2),
                    a_cancel_retries: 0,
                    refresh_after_open: Some(Duration::hours(23)),
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(2),
                kind: VerifiedSeedKind::Opened {
                    second_after: Duration::hours(2),
                    a_cancel_retries: 0,
                    refresh_after_open: Some(Duration::hours(25)),
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(3),
                kind: VerifiedSeedKind::HeldDisclosed {
                    second_after: Duration::hours(2),
                    disclose_after_hold: Duration::hours(5),
                    refresh_after_open: Some(Duration::hours(24)),
                },
            },
        ],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();

    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!(f.phase1.verified_opened, 3);
    assert_eq!(f.phase1.reopened_24h, 2);
    let out = f.render(None);
    assert!(
        out.contains(
            "report_reopen_rate 0.67  2 of 3 opened verified rooms refreshed at least 24h after opening"
        ),
        "{out}"
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn hold_and_disclose_counts_match_disclosed_and_expired_rooms(pool: PgPool) {
    let base = datetime!(2001-09-01 00:00 UTC);
    let now = datetime!(2001-09-25 00:00 UTC);

    insert_verified_seed(
        &pool,
        &[
            VerifiedSeedRoom {
                created: base + Duration::hours(1),
                kind: VerifiedSeedKind::HeldDisclosed {
                    second_after: Duration::hours(2),
                    disclose_after_hold: Duration::hours(1),
                    refresh_after_open: None,
                },
            },
            VerifiedSeedRoom {
                created: base + Duration::hours(2),
                kind: VerifiedSeedKind::HeldUnresolved {
                    second_after: Duration::hours(2),
                    expired: true,
                },
            },
        ],
        TEST_PRICE_WON,
        VERIFIED_CHECKS,
    )
    .await
    .unwrap();

    let f = load(&pool, None, None, now).await.unwrap();
    assert_eq!(f.phase1.hold_rooms, 2);
    assert_eq!(f.phase1.disclosed_rooms, 1);
    assert_eq!(f.phase1.verified_opened, 1);
    assert_eq!(f.phase1.refunded, 1);
    let out = f.render(None);
    assert!(out.contains("hold_rooms 2"), "{out}");
    assert!(out.contains("disclosed_rooms 1"), "{out}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn self_typed_output_preserves_trunk_prefix_verbatim(pool: PgPool) {
    let base = datetime!(2001-10-01 00:00 UTC);
    let now = datetime!(2001-10-20 12:00 UTC);
    let ids = insert_seed(
        &pool,
        &[
            opened(base + Duration::days(1), 2),
            expired(base + Duration::days(2)),
            waiting(now - Duration::days(2)),
        ],
    )
    .await
    .unwrap();
    let f = load(&pool, None, None, now).await.unwrap();
    let out = f.render(None);
    let expected_prefix = format!(
        "since all  rooms created from then\n\
         created 3  rooms created\n\
         opened 1  second partner submitted within 7 days\n\
         late 0  second partner submitted after 7 days, not counted as joined\n\
         expired 1  7 days passed without a second partner\n\
         pending 1  still inside 7 days, left out of the rate\n\
         accept_rate 0.50  1 of 2 settled rooms\n\
         same_client 0  of 1 opened rooms had both submits from one browser, or one address and user agent; an upper bound, since a couple on one network with the same phone and browser also counts\n\
         same_client_unknown 1  opened rooms where a submit carried no client mark\n\
         accept_rate_other_client 0.50  the accept rate with those rooms counted as not joined\n\
         median_hours 2  from creation to the second submit, over opened rooms\n\
         interest 0  rooms that asked for the verified Clean Pass\n\
         pending_rooms\n  {}  5d 0h left\n",
        ids[2]
    );
    assert!(
        out.starts_with(&expected_prefix),
        "expected trunk prefix:\n{expected_prefix}\ngot:\n{out}"
    );
}
