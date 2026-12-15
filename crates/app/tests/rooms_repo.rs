//! Rooms on real Postgres. Needs DATABASE_URL.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use enclave::{BoxFuture, Disclosures};
use engine::{PercentileTable, private_result, shared_report};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use verify::rooms::{
    CheckContext, Compute, ComputeError, EngineCompute, Invite, Outcome, Partner, PartnerInput,
    RoomError, RoomKey, RoomStatus, RoomStore, Submission, VerificationLevel,
};

/// The real engine over the synthetic table, counting its calls, or failing every compute.
struct Counting {
    engine: EngineCompute,
    calls: AtomicUsize,
    fail: bool,
}

impl Compute for Counting {
    fn check(
        &self,
        submission: &Submission,
        ctx: &CheckContext,
    ) -> Result<VerificationLevel, ComputeError> {
        self.engine.check(submission, ctx)
    }

    fn compute<'a>(
        &'a self,
        a: &'a Submission,
        b: &'a Submission,
        disclosures: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Box::pin(async { Err(ComputeError::Other("refused by the test")) });
        }
        self.engine.compute(a, b, disclosures)
    }
}

fn repo_path(relative: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

fn table() -> PercentileTable {
    let text = std::fs::read_to_string(repo_path("fixtures/mdis/synthetic-table.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn couple() -> Value {
    serde_json::from_slice(&std::fs::read(repo_path("fixtures/engine/couple-a.json")).unwrap())
        .unwrap()
}

async fn setup_with(fail: bool) -> (RoomStore, Arc<Counting>, PgPool) {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a running Postgres");
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .unwrap();
    verify::migrate(&pool).await.unwrap();
    setup_on(pool, fail)
}

/// The store over `pool`. A test that runs `RoomStore::expire_due` passes the database
/// `#[sqlx::test]` made for it, because that sweep expires every due room in the database,
/// including rooms other tests are still asserting on.
fn setup_on(pool: PgPool, fail: bool) -> (RoomStore, Arc<Counting>, PgPool) {
    let counting = Arc::new(Counting {
        engine: EngineCompute::new(table()),
        calls: AtomicUsize::new(0),
        fail,
    });
    (
        RoomStore::new(pool.clone(), counting.clone()),
        counting,
        pool,
    )
}

async fn setup() -> (RoomStore, Arc<Counting>, PgPool) {
    setup_with(false).await
}

/// One partner's half of fixtures/engine/couple-a.json.
fn input(partner: &str) -> PartnerInput {
    PartnerInput::from_json(couple()[partner].clone()).unwrap()
}

fn expected_shared(a: &PartnerInput, b: &PartnerInput, table: &PercentileTable) -> Value {
    serde_json::to_value(shared_report(a.engine(), b.engine(), table).unwrap()).unwrap()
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
    let submission = Submission::self_typed(level(), input(partner.as_str()));
    store
        .submit(invite.room_id, partner, token, key, &submission)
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
    let (store, engine, pool) = setup().await;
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
    assert!(!ciphertext.windows(9).any(|w| w == b"182000000"));

    let second = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap();
    assert_eq!(
        (second.from, second.to),
        (RoomStatus::WaitingForPartner, RoomStatus::Opened)
    );
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);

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
    let (a, b, table) = (input("a"), input("b"), table());
    assert_eq!(shared, expected_shared(&a, &b, &table));
    assert_eq!(
        private_a,
        serde_json::to_value(private_result(a.engine(), &table).unwrap()).unwrap()
    );
    assert_eq!(
        private_b,
        serde_json::to_value(private_result(b.engine(), &table).unwrap()).unwrap()
    );
    let expected: Value = serde_json::from_slice(
        &std::fs::read(repo_path("fixtures/engine/couple-a.expected.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(shared, expected["shared"]);
    assert_eq!(private_a, expected["a"]["private"]);
    assert_eq!(private_b, expected["b"]["private"]);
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
    assert_eq!(shared, expected_shared(&input("a"), &input("b"), &table()));
}

#[tokio::test]
async fn a_wrong_key_fails_without_changing_the_room() {
    let (store, engine, pool) = setup().await;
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
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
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
    let (store, engine, pool) = setup().await;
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
            matches!(rejected, Err(RoomError::Closed(RoomStatus::Opened))),
            "{rejected:?}"
        );
        let seconds = events(&pool, &invite)
            .await
            .iter()
            .filter(|e| *e == "SECOND_SUBMITTED")
            .count();
        assert_eq!(seconds, 1);
    }
    assert_eq!(engine.calls.load(Ordering::SeqCst), 10);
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
        let submission = Submission::self_typed(level(), input("a"));
        let err = store
            .submit(room, partner, token, &invite.key, &submission)
            .await
            .unwrap_err();
        assert!(matches!(err, RoomError::UnknownToken), "{err:?}");
    }
    assert_eq!(status(&store, &invite).await, RoomStatus::Created);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn an_overdue_room_expires_and_loses_its_ciphertext(pool: PgPool) {
    let (store, _, pool) = setup_on(pool, false);
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let fresh = store.create(&level()).await.unwrap();
    submit(&store, &fresh, Partner::A, &fresh.key)
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET created_at = created_at - interval '30 days' WHERE id = $1")
        .bind(invite.room_id.0)
        .execute(&pool)
        .await
        .unwrap();

    let expired = store.expire_due(OffsetDateTime::now_utc()).await.unwrap();
    assert_eq!(expired, 1);
    assert_eq!(status(&store, &invite).await, RoomStatus::Expired);
    assert_eq!(sealed_row(&pool, &invite).await, None);
    assert_eq!(status(&store, &fresh).await, RoomStatus::WaitingForPartner);
    assert!(sealed_row(&pool, &fresh).await.is_some());

    let err = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Closed(RoomStatus::Expired)),
        "{err:?}"
    );
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED", "TTL_EXPIRED"]
    );
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        0
    );
}

#[tokio::test]
async fn a_submit_after_the_ttl_expires_the_room_instead_of_opening_it() {
    let (store, engine, pool) = setup().await;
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
    assert_eq!(engine.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_failing_compute_leaves_the_room_and_its_ciphertext_as_they_were() {
    let (store, engine, pool) = setup_with(true).await;
    let invite = store.create(&level()).await.unwrap();
    submit(&store, &invite, Partner::A, &invite.key)
        .await
        .unwrap();
    let before = sealed_row(&pool, &invite).await.unwrap();
    let err = submit(&store, &invite, Partner::B, &invite.key)
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::Compute(_)), "{err:?}");
    assert_eq!(engine.calls.load(Ordering::SeqCst), 1);
    assert_eq!(status(&store, &invite).await, RoomStatus::WaitingForPartner);
    assert_eq!(sealed_row(&pool, &invite).await, Some(before));
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED"]
    );
}

#[tokio::test]
async fn an_input_the_table_cannot_place_is_refused_before_it_is_sealed() {
    let (store, _, pool) = setup().await;
    let invite = store.create(&level()).await.unwrap();
    let mut a = couple()["a"].clone();
    a["birth_year"] = json!(1901);
    let outside = PartnerInput::from_json(a).unwrap();
    let submission = Submission::self_typed(level(), outside);
    let err = store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &submission,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Compute(ComputeError::NoSingleSegment)),
        "{err:?}"
    );
    assert!(!err.to_string().contains("1901"));
    assert_eq!(status(&store, &invite).await, RoomStatus::Created);
    assert_eq!(sealed_row(&pool, &invite).await, None);
}

#[test]
fn a_malformed_input_is_refused_without_quoting_it() {
    let mut a = couple()["a"].clone();
    a["net_assets"] = json!("lots");
    assert!(PartnerInput::from_json(a).is_err());
    let mut a = couple()["a"].clone();
    a["take_home_monthly"] = json!(-5_000_123);
    let err = PartnerInput::from_json(a).unwrap_err();
    assert!(!err.to_string().contains("5000123"));
}
