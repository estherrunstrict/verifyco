//! Rooms on real Postgres. Needs DATABASE_URL.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::{Duration, OffsetDateTime};
use verify::rooms::state::TransitionError;
use verify::rooms::{
    Compute, ComputeError, Computed, Invite, Partner, PartnerInput, RoomError, RoomKey, RoomStatus,
    RoomStore, VerificationLevel,
};

/// Echoes which input it got as A and which as B, and counts its calls.
#[derive(Default)]
struct Echo {
    calls: AtomicUsize,
}

impl Compute for Echo {
    fn compute(&self, a: &PartnerInput, b: &PartnerInput) -> Result<Computed, ComputeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Computed {
            private_a: json!({ "saw": a.as_json()["tag"] }),
            private_b: json!({ "saw": b.as_json()["tag"] }),
            shared: json!({ "a": a.as_json()["tag"], "b": b.as_json()["tag"] }),
        })
    }
}

async fn setup() -> (RoomStore, Arc<Echo>, PgPool) {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a running Postgres");
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .unwrap();
    verify::migrate(&pool).await.unwrap();
    let echo = Arc::new(Echo::default());
    (RoomStore::new(pool.clone(), echo.clone()), echo, pool)
}

fn input(tag: &str) -> PartnerInput {
    PartnerInput::from_json(json!({ "tag": tag, "net_assets": 987_654_321 })).unwrap()
}

fn level() -> VerificationLevel {
    VerificationLevel::self_typed()
}

async fn submit(
    store: &RoomStore,
    invite: &Invite,
    partner: Partner,
    key: &RoomKey,
) -> Result<verify::rooms::SubmitOutcome, RoomError> {
    let token = match partner {
        Partner::A => &invite.token_a,
        Partner::B => &invite.token_b,
    };
    store
        .submit(
            invite.room_id,
            partner,
            token,
            key,
            level(),
            &input(partner.as_str()),
        )
        .await
}

async fn sealed_row(pool: &PgPool, invite: &Invite) -> Option<(String, Vec<u8>)> {
    sqlx::query_as("SELECT partner, ciphertext FROM sealed_inputs WHERE room_id = $1")
        .bind(invite.room_id.0)
        .fetch_optional(pool)
        .await
        .unwrap()
}

async fn events(pool: &PgPool, invite: &Invite) -> Vec<String> {
    sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
        .bind(invite.room_id.0)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn status(store: &RoomStore, invite: &Invite) -> RoomStatus {
    store.show(invite.room_id).await.unwrap().unwrap().status
}

#[tokio::test]
async fn second_submit_stores_results_and_deletes_the_ciphertext() {
    let (store, echo, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    let first = submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    assert_eq!(
        (first.from, first.to),
        (RoomStatus::Created, RoomStatus::WaitingForPartner)
    );
    let (partner, ciphertext) = sealed_row(&pool, &invite).await.unwrap();
    assert_eq!(partner, "a");
    assert!(!ciphertext.windows(9).any(|w| w == b"987654321"));

    let second = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap();
    assert_eq!(
        (second.from, second.to),
        (RoomStatus::WaitingForPartner, RoomStatus::Opened)
    );
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(echo.calls.load(Ordering::SeqCst), 1);

    let (shared, private_a, private_b): (Value, Value, Value) = sqlx::query_as(
        "SELECT r.shared_report, pa.private_result, pb.private_result FROM rooms r
         JOIN participants pa ON pa.room_id = r.id AND pa.partner = 'a'
         JOIN participants pb ON pb.room_id = r.id AND pb.partner = 'b'
         WHERE r.id = $1",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(shared, json!({ "a": "a", "b": "b" }));
    assert_eq!(private_a, json!({ "saw": "a" }));
    assert_eq!(private_b, json!({ "saw": "b" }));
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED", "SECOND_SUBMITTED"]
    );
}

#[tokio::test]
async fn partner_b_first_still_computes_in_a_b_order() {
    let (store, _, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let shared: Value = sqlx::query_scalar("SELECT shared_report FROM rooms WHERE id = $1")
        .bind(invite.room_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(shared, json!({ "a": "a", "b": "b" }));
}

#[tokio::test]
async fn a_wrong_key_fails_without_changing_the_room() {
    let (store, echo, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let before = sealed_row(&pool, &invite).await.unwrap();

    let mut hex = invite.key.to_hex();
    let flipped = if hex.starts_with('0') { "1" } else { "0" };
    hex.replace_range(0..1, flipped);
    let wrong = RoomKey::parse(&hex).unwrap();
    let err = submit(&store, &invite, Partner::B, &wrong)
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::WrongKey), "{err:?}");

    assert_eq!(status(&store, &invite).await, RoomStatus::WaitingForPartner);
    assert_eq!(sealed_row(&pool, &invite).await, Some(before));
    assert_eq!(echo.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED"]
    );
    let results: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM participants WHERE room_id = $1 AND private_result IS NOT NULL",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(results, 0);

    submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap();
    assert_eq!(status(&store, &invite).await, RoomStatus::Opened);
}

#[tokio::test]
async fn a_wrong_key_on_the_first_submit_is_refused_before_anything_is_stored() {
    let (store, _, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    let wrong = RoomKey::generate();
    let err = submit(&store, &invite, Partner::A, &wrong)
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::WrongKey), "{err:?}");
    assert_eq!(status(&store, &invite).await, RoomStatus::Created);
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(events(&pool, &invite).await, ["ROOM_CREATED"]);

    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let err = submit(&store, &invite, Partner::A, &wrong)
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::WrongKey), "{err:?}");
    submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap();
    assert_eq!(status(&store, &invite).await, RoomStatus::Opened);
}

#[tokio::test]
async fn two_concurrent_second_submits_open_the_room_once() {
    let (store, echo, pool) = setup().await;
    for _ in 0..10 {
        let invite = store.create(&level()).await.unwrap();
        submit(&store, &invite, Partner::A, &invite.key)
            .await
            .unwrap();
        let (one, two) = tokio::join!(
            submit(&store, &invite, Partner::B, &invite.key),
            submit(&store, &invite, Partner::B, &invite.key),
        );
        let oks = [&one, &two].iter().filter(|r| r.is_ok()).count();
        assert_eq!(oks, 1, "{one:?} {two:?}");
        let rejected = if one.is_ok() { two } else { one };
        assert!(
            matches!(
                rejected,
                Err(RoomError::Rejected(TransitionError::NotAllowed {
                    from: RoomStatus::Opened,
                    ..
                }))
            ),
            "{rejected:?}"
        );
        let seconds = events(&pool, &invite)
            .await
            .iter()
            .filter(|e| *e == "SECOND_SUBMITTED")
            .count();
        assert_eq!(seconds, 1);
    }
    assert_eq!(echo.calls.load(Ordering::SeqCst), 10);
}

#[tokio::test]
async fn resubmit_by_the_same_partner_replaces_the_ciphertext_with_one_event() {
    let (store, _, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let before = sealed_row(&pool, &invite).await.unwrap();
    let again = submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    assert_eq!(
        (again.from, again.to),
        (RoomStatus::WaitingForPartner, RoomStatus::WaitingForPartner)
    );
    let after = sealed_row(&pool, &invite).await.unwrap();
    assert_ne!(before.1, after.1);
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED"]
    );
}

#[tokio::test]
async fn a_token_only_works_for_its_own_room_and_partner() {
    let (store, _, _) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    let other = store.create(&level()).await.unwrap();
    let cases = [
        (invite.room_id, Partner::A, &invite.token_b),
        (invite.room_id, Partner::A, &other.token_a),
        (other.room_id, Partner::A, &invite.token_a),
    ];
    for (room, partner, token) in cases {
        let err = store
            .submit(room, partner, token, &invite.key, level(), &input("a"))
            .await
            .unwrap_err();
        assert!(matches!(err, RoomError::UnknownToken), "{err:?}");
    }
    assert_eq!(status(&store, &invite).await, RoomStatus::Created);
}

#[tokio::test]
async fn an_overdue_room_expires_and_loses_its_ciphertext() {
    let (store, _, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let fresh = store.create(&level()).await.unwrap();
    submit(&store, &fresh, Partner::A, &fresh.key)
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET created_at = created_at - interval '7 days' WHERE id = $1")
        .bind(invite.room_id.0)
        .execute(&pool)
        .await
        .unwrap();

    let expired = store.expire_due(OffsetDateTime::now_utc()).await.unwrap();
    assert!(expired >= 1);
    assert_eq!(status(&store, &invite).await, RoomStatus::Expired);
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(status(&store, &fresh).await, RoomStatus::WaitingForPartner);
    assert!(sealed_row(&pool, &fresh).await.is_some());

    let err = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RoomError::Rejected(TransitionError::NotAllowed {
                from: RoomStatus::Expired,
                ..
            })
        ),
        "{err:?}"
    );
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED", "TTL_EXPIRED"]
    );
    assert_eq!(
        store
            .expire_due(OffsetDateTime::now_utc() - Duration::days(30))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_submit_after_the_ttl_expires_the_room_instead_of_opening_it() {
    let (store, echo, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET created_at = created_at - interval '7 days' WHERE id = $1")
        .bind(invite.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    let err = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::Expired), "{err:?}");
    assert_eq!(status(&store, &invite).await, RoomStatus::Expired);
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(echo.calls.load(Ordering::SeqCst), 0);
}
