//! Rooms on real Postgres. Needs DATABASE_URL.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use enclave::{BoxFuture, Disclosures};
use engine::{PercentileTable, private_result, shared_report_with_plan};
use serde_json::{Value, json};
use sqlx::PgPool;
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

/// One partner's half of fixtures/engine/couple-a.json.
fn input(partner: &str) -> PartnerInput {
    PartnerInput::from_json(couple()[partner].clone()).unwrap()
}

fn expected_shared(a: &PartnerInput, b: &PartnerInput, table: &PercentileTable) -> Value {
    serde_json::to_value(shared_report_with_plan(a.engine(), b.engine(), table).unwrap()).unwrap()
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn second_submit_stores_results_and_deletes_the_ciphertext(pool: PgPool) {
    let (store, engine, pool) = setup_on(pool, false);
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
    let mut shared_core = shared.clone();
    assert!(shared_core["plan"]["combined_asset_band"].is_object());
    shared_core.as_object_mut().unwrap().remove("plan");
    assert_eq!(shared_core, expected["shared"]);
    assert_eq!(private_a, expected["a"]["private"]);
    assert_eq!(private_b, expected["b"]["private"]);
    assert_eq!(
        events(&pool, &invite).await,
        ["ROOM_CREATED", "FIRST_SUBMITTED", "SECOND_SUBMITTED"]
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn partner_b_first_still_computes_in_a_b_order(pool: PgPool) {
    let (store, _, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_wrong_key_fails_without_changing_the_room(pool: PgPool) {
    let (store, engine, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_wrong_key_on_the_first_submit_is_refused_before_anything_is_stored(pool: PgPool) {
    let (store, _, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn two_concurrent_second_submits_open_the_room_once(pool: PgPool) {
    let (store, engine, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn resubmit_by_the_same_partner_replaces_the_ciphertext_with_one_event(pool: PgPool) {
    let (store, _, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_token_only_works_for_its_own_room_and_partner(pool: PgPool) {
    let (store, _, _) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_submit_after_the_ttl_expires_the_room_instead_of_opening_it(pool: PgPool) {
    let (store, engine, pool) = setup_on(pool, false);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_failing_compute_leaves_the_room_and_its_ciphertext_as_they_were(pool: PgPool) {
    let (store, engine, pool) = setup_on(pool, true);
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn an_input_the_table_cannot_place_is_refused_before_it_is_sealed(pool: PgPool) {
    let (store, _, pool) = setup_on(pool, false);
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
