use std::collections::BTreeSet;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use enclave::{
    Answers, AuthMethod, BirthDate, BoxFuture, Carrier, CheckKind, CivilDate, CoarseInput,
    CombineOutput, DisclosureChoice, EnclaveKeys, FakeProvider, Identity, KeyRing, PartnerHeader,
    PartnerToken, PinnedKey, Provider, ReportToken, Secret, SessionSpec, TOKEN_VERSION, TaxYears,
    UnixSeconds, VerifiedLevel, combine, refresh, to_verified_input,
};
use engine::{NetAssets, PercentileTable};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;
use verify::config::{DEFAULT_FAKE_WEBHOOK_SECRET, DEFAULT_VERIFIED_PRICE_WON};
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::payments::confirm::{ConfirmInput, confirm_payment};
use verify::payments::fake::FakeGateway;
use verify::rooms::{
    ComputeError, DispatchCompute, EngineCompute, Partner, ReportRead, RoomError, RoomId,
    RoomStatus, RoomStore, Submission, VerificationLevel,
};

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct LogWriter;

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        LOG.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_logs() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_writer(|| LogWriter)
            .with_ansi(false)
            .init();
    });
}

fn logs() -> String {
    String::from_utf8_lossy(&LOG.lock().unwrap()).into_owned()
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

fn self_typed_input(partner: &str) -> Value {
    let couple: Value =
        serde_json::from_slice(&std::fs::read(repo_path("fixtures/engine/couple-a.json")).unwrap())
            .unwrap();
    couple[partner].clone()
}

struct InProcessEnclave {
    ring: KeyRing,
    pinned: PinnedKey,
    table: PercentileTable,
    provider: FakeProvider,
    report_ttl_secs: i64,
    combine_calls: AtomicUsize,
    combine_delay: Duration,
}

impl InProcessEnclave {
    fn new(report_ttl_secs: i64) -> Self {
        let keys = EnclaveKeys::ephemeral();
        let pinned = PinnedKey::from_verifying_key(keys.verifying_key());
        Self {
            ring: KeyRing::single(keys),
            pinned,
            table: table(),
            provider: FakeProvider::new(),
            report_ttl_secs,
            combine_calls: AtomicUsize::new(0),
            combine_delay: Duration::ZERO,
        }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.combine_delay = delay;
        self
    }

    async fn mint_token(
        &self,
        room_id: RoomId,
        partner: Partner,
        level: VerifiedLevel,
        persona: &str,
        disclosure: DisclosureChoice,
        expires_in_secs: i64,
    ) -> PartnerToken {
        let net_assets = match partner {
            Partner::A => 150_000_000,
            Partner::B => 190_000_000,
        };
        let identity = Secret::new(Identity {
            name: format!("테스트 {persona}"),
            birth_date: BirthDate {
                year: 1994,
                month: 4,
                day: 17,
            },
            phone: "01012345678".into(),
            rrn_back: String::new(),
            include_wetax: false,
            carrier: Carrier::Kt,
        });
        let pending = self
            .provider
            .start(&identity, AuthMethod::Kakao)
            .await
            .unwrap();
        assert!(self.provider.approve(pending.handle()));
        let scrape = self
            .provider
            .fetch(
                pending,
                TaxYears::last_three(CivilDate {
                    year: 2026,
                    month: 12,
                    day: 15,
                }),
            )
            .await
            .unwrap();
        let answers = Answers {
            allowance_to_parents: engine::AllowanceToParents::None,
            rent_by_transfer: engine::RentByTransfer::From500kTo1m,
            other_transfers: engine::OtherTransfers::None,
        };
        let verified =
            to_verified_input(scrape, answers, NetAssets::new(net_assets).unwrap()).unwrap();
        let coarse = CoarseInput::from_verified(verified, &level.checks).unwrap();
        let now = UnixSeconds::now();
        let issued_at = if expires_in_secs <= 0 {
            UnixSeconds(now.0 + expires_in_secs - 60)
        } else {
            now
        };
        let header = PartnerHeader {
            version: TOKEN_VERSION,
            room_id: enclave::RoomId::from_bytes(*room_id.0.as_bytes()),
            partner: partner.to_enclave(),
            level,
            years_used: coarse.years_used(),
            issued_at,
            expires_at: UnixSeconds(now.0 + expires_in_secs),
        };
        PartnerToken::seal(self.ring.active(), &header, &coarse, disclosure).unwrap()
    }
}

impl EnclaveClient for InProcessEnclave {
    fn create_session<'a>(
        &'a self,
        _spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async { Err(EnclaveError::Transport) })
    }

    fn combine<'a>(
        &'a self,
        input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<CombineOutput, EnclaveError>> {
        Box::pin(async move {
            self.combine_calls.fetch_add(1, Ordering::SeqCst);
            if !self.combine_delay.is_zero() {
                tokio::time::sleep(self.combine_delay).await;
            }
            combine(
                &self.ring,
                &self.table,
                &input.token_a,
                &input.token_b,
                input.disclosures,
                self.report_ttl_secs,
                UnixSeconds::now(),
            )
            .map_err(|err| EnclaveError::Rejected {
                status: 400,
                code: err.code().to_owned(),
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>> {
        Box::pin(async move {
            refresh(&self.ring, token, self.report_ttl_secs, UnixSeconds::now()).map_err(|err| {
                EnclaveError::Rejected {
                    status: 400,
                    code: err.code().to_owned(),
                }
            })
        })
    }

    fn verifying_key(&self) -> &PinnedKey {
        &self.pinned
    }
}

fn make_store(pool: PgPool, enclave: Arc<InProcessEnclave>) -> RoomStore {
    let compute = Arc::new(DispatchCompute::new(
        Arc::new(EngineCompute::new(table())),
        Some(enclave as Arc<dyn EnclaveClient>),
    ));
    RoomStore::new(pool, compute)
}

async fn pay_room(pool: &PgPool, room_id: RoomId) {
    let gateway = FakeGateway::new(pool.clone(), DEFAULT_FAKE_WEBHOOK_SECRET);
    confirm_payment(
        pool,
        &gateway,
        DEFAULT_VERIFIED_PRICE_WON,
        ConfirmInput {
            room_id,
            payment_key: format!("test-pk-{}", room_id.0),
            amount_won: DEFAULT_VERIFIED_PRICE_WON,
        },
    )
    .await
    .unwrap();
}

async fn sealed_count(pool: &PgPool, room_id: RoomId) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sealed_inputs WHERE room_id = $1")
        .bind(room_id.0)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn events(pool: &PgPool, room_id: RoomId) -> Vec<String> {
    sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
        .bind(room_id.0)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn dump_room_text(pool: &PgPool, room_id: RoomId) -> String {
    let mut out = String::new();
    for query in [
        "SELECT r::text FROM rooms r WHERE id = $1",
        "SELECT p::text FROM participants p WHERE room_id = $1",
        "SELECT s::text FROM sealed_inputs s WHERE room_id = $1",
        "SELECT e::text FROM room_events e WHERE room_id = $1",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query)
            .bind(room_id.0)
            .fetch_all(pool)
            .await
            .unwrap();
        out.push_str(&rows.join("\n"));
        out.push('\n');
    }
    out
}

struct TestServer {
    addr: std::net::SocketAddr,
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| {
            panic!(
                "invalid json ({e}) status={} body={}",
                self.status, self.body
            )
        })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

async fn spawn_http(pool: PgPool, enclave: Arc<InProcessEnclave>) -> TestServer {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = verify::http::app_with_enclave(
        pool.clone(),
        table(),
        Some(enclave.clone() as Arc<dyn EnclaveClient>),
        CheckKind::ALL.into_iter().collect(),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer { addr }
}

impl TestServer {
    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        self.send_with(method, path, body, "").await
    }

    async fn send_with(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        extra_headers: &str,
    ) -> Reply {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut stream = TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let raw = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = if head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            dechunk(body)
        } else {
            body.to_owned()
        };
        Reply {
            status,
            head: head.to_owned(),
            body,
        }
    }
}

fn dechunk(mut body: &str) -> String {
    let mut out = String::new();
    loop {
        let (size, rest) = body.split_once("\r\n").unwrap();
        let size = usize::from_str_radix(size.trim(), 16).unwrap();
        if size == 0 {
            return out;
        }
        out.push_str(&rest[..size]);
        body = &rest[size + 2..];
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn partner_b_cannot_submit_before_a_and_opening_deletes_both_sealed_tokens(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());
    let level = VerificationLevel::verified_all_checks();
    let invite = store.create(&level).await.unwrap();
    pay_room(&pool, invite.room_id).await;

    let token_a = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let token_b = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;

    let early_b = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(token_b.clone()),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            early_b,
            RoomError::Rejected(verify::rooms::state::TransitionError::NotAllowed { .. })
        ),
        "{early_b:?}"
    );
    assert_eq!(sealed_count(&pool, invite.room_id).await, 0);

    let first = store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(token_a.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        (first.from, first.to),
        (RoomStatus::Created, RoomStatus::WaitingForPartner)
    );
    assert_eq!(sealed_count(&pool, invite.room_id).await, 1);

    let waiting_dump = dump_room_text(&pool, invite.room_id).await;
    assert!(!waiting_dump.contains(token_a.as_str()));
    assert!(!waiting_dump.contains("steady"));
    assert!(!waiting_dump.contains("150000000"));

    let second = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(token_b),
        )
        .await
        .unwrap();
    assert_eq!(
        (second.from, second.to),
        (RoomStatus::WaitingForPartner, RoomStatus::Opened)
    );
    assert_eq!(sealed_count(&pool, invite.room_id).await, 0);

    let (has_shared, has_token, hold_state): (bool, bool, Option<String>) = sqlx::query_as(
        "SELECT shared_report IS NOT NULL, report_token IS NOT NULL, hold_state
         FROM rooms WHERE id = $1",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!has_shared);
    assert!(has_token);
    assert_eq!(hold_state, None);

    let (plain_priv, sealed_priv): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE private_result IS NOT NULL),
                count(*) FILTER (WHERE sealed_private IS NOT NULL)
         FROM participants WHERE room_id = $1",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((plain_priv, sealed_priv), (0, 2));

    let read = store
        .read_report(invite.room_id, OffsetDateTime::now_utc())
        .await
        .unwrap();
    let ReportRead::Verified(verified) = read else {
        panic!("expected Verified report, got {read:?}");
    };
    assert!(verified.report.three_year.is_some());
    assert!(verified.report.clean_pass.as_ref().unwrap().all_clear);
    assert!(verified.disclosed_checks.is_empty());
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn hold_keeps_both_tokens_and_expiry_deletes_tokens_and_notices(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());
    let invite = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite.room_id).await;

    let token_a = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let token_b = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;

    store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(token_a),
        )
        .await
        .unwrap();
    let held = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(token_b),
        )
        .await
        .unwrap();
    assert_eq!(
        (held.from, held.to),
        (RoomStatus::WaitingForPartner, RoomStatus::Held)
    );
    assert_eq!(sealed_count(&pool, invite.room_id).await, 2);
    assert_eq!(
        events(&pool, invite.room_id).await,
        [
            "ROOM_CREATED",
            "PAYMENT_CONFIRMED",
            "FIRST_SUBMITTED",
            "SECOND_SUBMITTED",
            "HOLD_REQUIRED"
        ]
    );

    let participants_text: Vec<String> =
        sqlx::query_scalar("SELECT p::text FROM participants p WHERE room_id = $1")
            .bind(invite.room_id.0)
            .fetch_all(&pool)
            .await
            .unwrap();
    let joined = participants_text.join("\n");
    for forbidden in ["local_tax", "national_tax", "health_insurance", "지방세"] {
        assert!(
            !joined.contains(forbidden),
            "participants leaked {forbidden}"
        );
    }

    sqlx::query(
        "UPDATE rooms
         SET created_at = created_at - interval '7 days',
             paid_at = paid_at - interval '7 days'
         WHERE id = $1",
    )
    .bind(invite.room_id.0)
    .execute(&pool)
    .await
    .unwrap();
    let expired = store.expire_due(OffsetDateTime::now_utc()).await.unwrap();
    assert_eq!(expired, 1);

    let view = store.show(invite.room_id).await.unwrap().unwrap();
    assert_eq!(view.status, RoomStatus::Expired);
    assert_eq!(sealed_count(&pool, invite.room_id).await, 0);
    let (hold_state, notices): (Option<String>, i64) = sqlx::query_as(
        "SELECT r.hold_state,
                (SELECT count(*) FROM participants p
                 WHERE p.room_id = r.id AND p.sealed_private IS NOT NULL)
         FROM rooms r WHERE r.id = $1",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(hold_state, None);
    assert_eq!(notices, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn token_for_another_room_or_partner_or_check_set_is_refused_without_changing_room(
    pool: PgPool,
) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());
    let invite = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite.room_id).await;
    let other_room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, other_room.room_id).await;

    let token_a = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(token_a),
        )
        .await
        .unwrap();

    let wrong_room_b = enclave
        .mint_token(
            other_room.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let err = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(wrong_room_b),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Compute(ComputeError::TokenRoomMismatch)),
        "{err:?}"
    );

    let wrong_partner = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let err = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(wrong_partner),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Compute(ComputeError::TokenPartnerMismatch)),
        "{err:?}"
    );

    let subset_checks = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::with_checks([CheckKind::NationalTax, CheckKind::LocalTax]),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let err = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(subset_checks),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RoomError::Rejected(verify::rooms::state::TransitionError::LevelMismatch { .. })
        ),
        "{err:?}"
    );

    let expired_b = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            -10,
        )
        .await;
    let err = store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(expired_b),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Compute(ComputeError::TokenExpired)),
        "{err:?}"
    );

    let view = store.show(invite.room_id).await.unwrap().unwrap();
    assert_eq!(view.status, RoomStatus::WaitingForPartner);
    assert_eq!(view.sealed_by, BTreeSet::from([Partner::A]));
    assert_eq!(
        events(&pool, invite.room_id).await,
        ["ROOM_CREATED", "PAYMENT_CONFIRMED", "FIRST_SUBMITTED"]
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_second_submits_combine_once_for_both_open_and_held(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());

    for (persona_b, expected_status) in [
        ("rising", RoomStatus::Opened),
        ("local-tax", RoomStatus::Held),
    ] {
        let calls_before = enclave.combine_calls.load(Ordering::SeqCst);
        let invite = store
            .create(&VerificationLevel::verified_all_checks())
            .await
            .unwrap();
        pay_room(&pool, invite.room_id).await;
        let token_a = enclave
            .mint_token(
                invite.room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "steady",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let token_b = enclave
            .mint_token(
                invite.room_id,
                Partner::B,
                VerifiedLevel::all_checks(),
                persona_b,
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        store
            .submit(
                invite.room_id,
                Partner::A,
                &invite.token_a,
                &invite.key,
                &Submission::verified(token_a),
            )
            .await
            .unwrap();

        let sub1 = Submission::verified(token_b.clone());
        let sub2 = Submission::verified(token_b);
        let (r1, r2) = tokio::join!(
            store.submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                &sub1
            ),
            store.submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                &sub2
            ),
        );
        let oks: Vec<_> = [&r1, &r2]
            .into_iter()
            .filter_map(|r| r.as_ref().ok())
            .collect();
        assert_eq!(oks.len(), 1, "{r1:?} {r2:?}");
        assert_eq!(oks[0].to, expected_status);
        let rejected = if r1.is_ok() { r2 } else { r1 };
        assert!(
            matches!(rejected, Err(RoomError::Closed(s)) if s == expected_status),
            "{rejected:?}"
        );
        assert_eq!(
            enclave.combine_calls.load(Ordering::SeqCst) - calls_before,
            1
        );
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn combine_timeout_rolls_back_so_partner_can_retry(pool: PgPool) {
    let slow_enclave = Arc::new(InProcessEnclave::new(3600).with_delay(Duration::from_millis(200)));
    let slow_store = make_store(pool.clone(), slow_enclave.clone())
        .with_combine_timeout(Duration::from_millis(50));

    let invite = slow_store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite.room_id).await;
    let token_a = slow_enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let token_b = slow_enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;

    slow_store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(token_a),
        )
        .await
        .unwrap();

    let err = slow_store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(token_b.clone()),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, RoomError::Compute(ComputeError::TimedOut)),
        "{err:?}"
    );
    assert_eq!(
        slow_store
            .show(invite.room_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RoomStatus::WaitingForPartner
    );
    assert_eq!(sealed_count(&pool, invite.room_id).await, 1);
    assert_eq!(
        events(&pool, invite.room_id).await,
        ["ROOM_CREATED", "PAYMENT_CONFIRMED", "FIRST_SUBMITTED"]
    );

    let retry_store = slow_store.with_combine_timeout(Duration::from_secs(2));
    let opened = retry_store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(token_b),
        )
        .await
        .unwrap();
    assert_eq!(opened.to, RoomStatus::Opened);
    assert_eq!(sealed_count(&pool, invite.room_id).await, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn both_flagged_hold_disclose_and_reverify_flows(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());

    let invite = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite.room_id).await;
    let tok_a = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "national-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let tok_b = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(tok_a),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                &Submission::verified(tok_b),
            )
            .await
            .unwrap()
            .to,
        RoomStatus::Held
    );
    assert_eq!(
        store
            .disclose(invite.room_id, Partner::A, &invite.token_a, &invite.key)
            .await
            .unwrap()
            .to,
        RoomStatus::Held
    );
    let calls_before_repeat = enclave.combine_calls.load(Ordering::SeqCst);
    assert_eq!(
        store
            .disclose(invite.room_id, Partner::A, &invite.token_a, &invite.key)
            .await
            .unwrap()
            .to,
        RoomStatus::Held
    );
    assert_eq!(
        enclave.combine_calls.load(Ordering::SeqCst),
        calls_before_repeat
    );
    assert_eq!(
        store
            .disclose(invite.room_id, Partner::B, &invite.token_b, &invite.key)
            .await
            .unwrap()
            .to,
        RoomStatus::Opened
    );
    let ReportRead::Verified(rep) = store
        .read_report(invite.room_id, OffsetDateTime::now_utc())
        .await
        .unwrap()
    else {
        panic!("expected verified report");
    };
    assert_eq!(
        rep.disclosed_checks,
        vec![CheckKind::NationalTax, CheckKind::LocalTax]
    );

    let invite2 = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite2.room_id).await;
    let tok_a2 = enclave
        .mint_token(
            invite2.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "national-tax",
            DisclosureChoice::Disclose,
            3600,
        )
        .await;
    let tok_b2 = enclave
        .mint_token(
            invite2.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    store
        .submit(
            invite2.room_id,
            Partner::A,
            &invite2.token_a,
            &invite2.key,
            &Submission::verified(tok_a2),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .submit(
                invite2.room_id,
                Partner::B,
                &invite2.token_b,
                &invite2.key,
                &Submission::verified(tok_b2),
            )
            .await
            .unwrap()
            .to,
        RoomStatus::Held
    );
    assert_eq!(
        store
            .disclose(invite2.room_id, Partner::B, &invite2.token_b, &invite2.key)
            .await
            .unwrap()
            .to,
        RoomStatus::Opened
    );

    let invite3 = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite3.room_id).await;
    let tok_a3 = enclave
        .mint_token(
            invite3.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "national-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let tok_b3 = enclave
        .mint_token(
            invite3.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    store
        .submit(
            invite3.room_id,
            Partner::A,
            &invite3.token_a,
            &invite3.key,
            &Submission::verified(tok_a3),
        )
        .await
        .unwrap();
    store
        .submit(
            invite3.room_id,
            Partner::B,
            &invite3.token_b,
            &invite3.key,
            &Submission::verified(tok_b3),
        )
        .await
        .unwrap();
    store
        .disclose(invite3.room_id, Partner::A, &invite3.token_a, &invite3.key)
        .await
        .unwrap();

    let clean_a3 = enclave
        .mint_token(
            invite3.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    assert_eq!(
        store
            .reverify(
                invite3.room_id,
                Partner::A,
                &invite3.token_a,
                &invite3.key,
                &clean_a3,
            )
            .await
            .unwrap()
            .to,
        RoomStatus::Held
    );
    assert!(matches!(
        store
            .disclose(invite3.room_id, Partner::A, &invite3.token_a, &invite3.key)
            .await,
        Err(RoomError::Rejected(
            verify::rooms::state::TransitionError::NotAllowed { .. }
        ))
    ));
    let clean_b3 = enclave
        .mint_token(
            invite3.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    assert_eq!(
        store
            .reverify(
                invite3.room_id,
                Partner::B,
                &invite3.token_b,
                &invite3.key,
                &clean_b3,
            )
            .await
            .unwrap()
            .to,
        RoomStatus::Opened
    );
    let ReportRead::Verified(rep3) = store
        .read_report(invite3.room_id, OffsetDateTime::now_utc())
        .await
        .unwrap()
    else {
        panic!("expected verified report");
    };
    assert!(rep3.report.clean_pass.unwrap().all_clear);
    assert!(rep3.disclosed_checks.is_empty());
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn http_verified_hold_disclose_reverify_level_mismatch_and_invite_gating(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let s = spawn_http(pool.clone(), enclave.clone()).await;

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await;
    assert_eq!(created.status, 201);
    let v = created.json();
    let room_id = RoomId(Uuid::parse_str(v["room_id"].as_str().unwrap()).unwrap());
    let tok_a_hex = v["token_a"].as_str().unwrap().to_owned();
    let tok_b_hex = v["token_b"].as_str().unwrap().to_owned();
    let key = v["key"].as_str().unwrap().to_owned();

    let early_invite = s.send("GET", &format!("/r/{tok_a_hex}/invite"), None).await;
    assert_eq!(early_invite.status, 303);
    assert_eq!(
        early_invite.header("location"),
        Some(format!("/r/{tok_a_hex}/checkout").as_str())
    );
    pay_room(&pool, room_id).await;

    let wrong_body = s
        .send(
            "POST",
            &format!("/api/r/{tok_a_hex}/submit"),
            Some(&json!({
                "key": key,
                "level": "SELF_TYPED",
                "input": self_typed_input("a"),
            })),
        )
        .await;
    assert_eq!(
        (wrong_body.status, wrong_body.json()),
        (409, json!({ "error": "level_mismatch" }))
    );

    let unknown_field = s
        .send(
            "POST",
            &format!("/api/r/{tok_a_hex}/submit"),
            Some(&json!({
                "key": key,
                "partner_token": "abc",
                "identity": { "name": "test" },
            })),
        )
        .await;
    assert_eq!(unknown_field.status, 400);

    let self_room = s.send("POST", "/api/rooms", None).await.json();
    let self_a = self_room["token_a"].as_str().unwrap();
    let self_key = self_room["key"].as_str().unwrap();
    let pt_a = enclave
        .mint_token(
            room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let tok_to_self = s
        .send(
            "POST",
            &format!("/api/r/{self_a}/submit"),
            Some(&json!({ "key": self_key, "partner_token": pt_a.as_str() })),
        )
        .await;
    assert_eq!(
        (tok_to_self.status, tok_to_self.json()),
        (409, json!({ "error": "level_mismatch" }))
    );

    let sub_a = s
        .send(
            "POST",
            &format!("/api/r/{tok_a_hex}/submit"),
            Some(&json!({ "key": key, "partner_token": pt_a.as_str() })),
        )
        .await;
    assert_eq!(
        (sub_a.status, sub_a.json()),
        (
            200,
            json!({ "from": "CREATED", "to": "WAITING_FOR_PARTNER" })
        )
    );
    let ready_invite = s.send("GET", &format!("/r/{tok_a_hex}/invite"), None).await;
    assert_eq!(ready_invite.status, 200);

    let pt_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let sub_b = s
        .send(
            "POST",
            &format!("/api/r/{tok_b_hex}/submit"),
            Some(&json!({ "key": key, "partner_token": pt_b.as_str() })),
        )
        .await;
    assert_eq!(
        (sub_b.status, sub_b.json()),
        (200, json!({ "from": "WAITING_FOR_PARTNER", "to": "HELD" }))
    );

    let status_a = s
        .send("GET", &format!("/api/r/{tok_a_hex}/status"), None)
        .await;
    assert_eq!(status_a.json(), json!({ "status": "HELD" }));
    let report_a = s
        .send("GET", &format!("/api/r/{tok_a_hex}/report"), None)
        .await;
    assert_eq!(report_a.status, 200);
    assert_eq!(report_a.json(), json!({ "status": "HELD" }));
    for forbidden in ["local_tax", "지방세", "\"b\"", "partner"] {
        assert!(
            !report_a.body.contains(forbidden),
            "hold leaked {forbidden}"
        );
    }

    let priv_b = s
        .send(
            "POST",
            &format!("/api/r/{tok_b_hex}/private"),
            Some(&json!({ "key": key })),
        )
        .await;
    assert_eq!(priv_b.status, 200);
    let pb = priv_b.json();
    assert_eq!(pb["flagged"], json!(true));
    assert_eq!(pb["failed_checks"], json!(["local_tax"]));
    assert_eq!(pb["failed_check_labels"], json!(["지방세 체납"]));

    let priv_a = s
        .send(
            "POST",
            &format!("/api/r/{tok_a_hex}/private"),
            Some(&json!({ "key": key })),
        )
        .await;
    assert_eq!(priv_a.status, 200);
    assert_eq!(priv_a.json()["flagged"], json!(false));
    assert_eq!(priv_a.json()["failed_checks"], json!([]));

    let disc_a = s
        .send(
            "POST",
            &format!("/api/r/{tok_a_hex}/disclose"),
            Some(&json!({ "key": key })),
        )
        .await;
    assert_eq!(
        (disc_a.status, disc_a.json()),
        (409, json!({ "error": "not_allowed" }))
    );
    let disc_b = s
        .send(
            "POST",
            &format!("/api/r/{tok_b_hex}/disclose"),
            Some(&json!({ "key": key })),
        )
        .await;
    assert_eq!(
        (disc_b.status, disc_b.json()),
        (200, json!({ "from": "HELD", "to": "OPENED" }))
    );
    assert_eq!(sealed_count(&pool, room_id).await, 0);

    let open_report = s
        .send("GET", &format!("/api/r/{tok_a_hex}/report"), None)
        .await;
    assert_eq!(open_report.status, 200);
    let rj = open_report.json();
    assert_eq!(rj["status"], json!("OPENED"));
    assert_eq!(rj["disclosed_checks"], json!(["local_tax"]));
    assert_eq!(rj["disclosed_check_labels"], json!(["지방세 체납"]));

    let created2 = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id2 = RoomId(Uuid::parse_str(created2["room_id"].as_str().unwrap()).unwrap());
    pay_room(&pool, room_id2).await;
    let a2 = created2["token_a"].as_str().unwrap();
    let b2 = created2["token_b"].as_str().unwrap();
    let k2 = created2["key"].as_str().unwrap();
    let pt_a2 = enclave
        .mint_token(
            room_id2,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let pt_b2_bad = enclave
        .mint_token(
            room_id2,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    s.send(
        "POST",
        &format!("/api/r/{a2}/submit"),
        Some(&json!({ "key": k2, "partner_token": pt_a2.as_str() })),
    )
    .await;
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{b2}/submit"),
            Some(&json!({ "key": k2, "partner_token": pt_b2_bad.as_str() })),
        )
        .await
        .json()["to"],
        json!("HELD")
    );
    let pt_b2_clean = enclave
        .mint_token(
            room_id2,
            Partner::B,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let rev = s
        .send(
            "POST",
            &format!("/api/r/{b2}/reverify"),
            Some(&json!({ "key": k2, "partner_token": pt_b2_clean.as_str() })),
        )
        .await;
    assert_eq!(
        (rev.status, rev.json()),
        (200, json!({ "from": "HELD", "to": "OPENED" }))
    );
    let rep2 = s
        .send("GET", &format!("/api/r/{a2}/report"), None)
        .await
        .json();
    assert_eq!(rep2["report"]["clean_pass"]["all_clear"], json!(true));
    assert_eq!(rep2["disclosed_checks"], json!([]));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn report_token_expiry_refresh_limit_tamper_and_retention_sweep(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(1));
    let s = spawn_http(pool.clone(), enclave.clone()).await;

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = RoomId(Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap());
    pay_room(&pool, room_id).await;
    let a = created["token_a"].as_str().unwrap().to_owned();
    let b = created["token_b"].as_str().unwrap().to_owned();
    let k = created["key"].as_str().unwrap().to_owned();

    let pt_a = enclave
        .mint_token(
            room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let pt_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    s.send(
        "POST",
        &format!("/api/r/{a}/submit"),
        Some(&json!({ "key": k, "partner_token": pt_a.as_str() })),
    )
    .await;
    s.send(
        "POST",
        &format!("/api/r/{b}/submit"),
        Some(&json!({ "key": k, "partner_token": pt_b.as_str() })),
    )
    .await;

    tokio::time::sleep(Duration::from_millis(1200)).await;
    let expired = s.send("GET", &format!("/api/r/{a}/report"), None).await;
    assert_eq!(
        (expired.status, expired.json()),
        (410, json!({ "error": "token_expired" }))
    );

    for i in 1..=10 {
        let refreshed = s
            .send("POST", &format!("/api/r/{a}/report/refresh"), None)
            .await;
        assert_eq!(refreshed.status, 200, "refresh #{i}: {}", refreshed.body);
        assert_eq!(refreshed.json()["status"], json!("OPENED"));
    }
    let eleventh = s
        .send("POST", &format!("/api/r/{a}/report/refresh"), None)
        .await;
    assert_eq!(
        (eleventh.status, eleventh.json()),
        (429, json!({ "error": "refresh_limit_reached" }))
    );
    let refresh_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM room_events WHERE room_id = $1 AND event = 'REPORT_REFRESHED'",
    )
    .bind(room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refresh_rows, 10);

    let orig_token: String = sqlx::query_scalar("SELECT report_token FROM rooms WHERE id = $1")
        .bind(room_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut tampered = orig_token.clone().into_bytes();
    let idx = tampered.len() / 2;
    tampered[idx] = if tampered[idx] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(tampered).unwrap();
    sqlx::query("UPDATE rooms SET report_token = $2 WHERE id = $1")
        .bind(room_id.0)
        .bind(&tampered)
        .execute(&pool)
        .await
        .unwrap();

    let bad = s.send("GET", &format!("/api/r/{a}/report"), None).await;
    assert_eq!(
        (bad.status, bad.json()),
        (500, json!({ "error": "invalid_report_token" }))
    );
    let expected_log = format!("report token invalid room={}", room_id.0);
    let log_text = logs();
    assert!(log_text.contains(&expected_log), "missing log: {log_text}");
    assert!(
        !log_text.contains("150000000"),
        "unexpected leak in logs: {log_text}"
    );
    assert!(
        !log_text.contains(&tampered),
        "tampered token in logs: {log_text}"
    );
    let has_two_decimal_ms = log_text
        .split("ms=")
        .skip(1)
        .filter_map(|rest| rest.split_whitespace().next())
        .any(|val| {
            let Some((whole, frac)) = val.split_once('.') else {
                return false;
            };
            !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && frac.len() == 2
                && frac.bytes().all(|b| b.is_ascii_digit())
        });
    assert!(
        has_two_decimal_ms,
        "expected fixed 2-decimal ms= in logs: {log_text}"
    );

    sqlx::query(
        "UPDATE rooms SET report_token = $2, opened_at = opened_at - interval '7 days' WHERE id = $1",
    )
    .bind(room_id.0)
    .bind(&orig_token)
    .execute(&pool)
    .await
    .unwrap();
    let store = make_store(pool.clone(), enclave.clone());
    let swept = store
        .sweep_retention(OffsetDateTime::now_utc(), time::Duration::days(7))
        .await
        .unwrap();
    assert_eq!(swept, 1);

    let after_report = s.send("GET", &format!("/api/r/{a}/report"), None).await;
    assert_eq!(
        (after_report.status, after_report.json()),
        (410, json!({ "error": "retention_expired" }))
    );
    let after_refresh = s
        .send("POST", &format!("/api/r/{a}/report/refresh"), None)
        .await;
    assert_eq!(
        (after_refresh.status, after_refresh.json()),
        (410, json!({ "error": "retention_expired" }))
    );
    let after_private = s
        .send(
            "POST",
            &format!("/api/r/{a}/private"),
            Some(&json!({ "key": k })),
        )
        .await;
    assert_eq!(
        (after_private.status, after_private.json()),
        (410, json!({ "error": "retention_expired" }))
    );
    let view = store.show(room_id).await.unwrap().unwrap();
    assert_eq!(view.status, RoomStatus::Opened);
    assert_eq!(view.results_stored, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn cross_room_report_token_transplant_is_refused(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());
    let level = VerificationLevel::verified_all_checks();

    let open_room = async |store: &RoomStore| {
        let inv = store.create(&level).await.unwrap();
        pay_room(&pool, inv.room_id).await;
        let pa = enclave
            .mint_token(
                inv.room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "steady",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let pb = enclave
            .mint_token(
                inv.room_id,
                Partner::B,
                VerifiedLevel::all_checks(),
                "rising",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        store
            .submit(
                inv.room_id,
                Partner::A,
                &inv.token_a,
                &inv.key,
                &Submission::verified(pa),
            )
            .await
            .unwrap();
        store
            .submit(
                inv.room_id,
                Partner::B,
                &inv.token_b,
                &inv.key,
                &Submission::verified(pb),
            )
            .await
            .unwrap();
        inv.room_id
    };

    let r1 = open_room(&store).await;
    let r2 = open_room(&store).await;
    let token_r1: String = sqlx::query_scalar("SELECT report_token FROM rooms WHERE id = $1")
        .bind(r1.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET report_token = $2 WHERE id = $1")
        .bind(r2.0)
        .bind(&token_r1)
        .execute(&pool)
        .await
        .unwrap();

    let err = store
        .read_report(r2, OffsetDateTime::now_utc())
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::InvalidReportToken), "{err:?}");
    let err = store
        .refresh_report(r2, OffsetDateTime::now_utc())
        .await
        .unwrap_err();
    assert!(matches!(err, RoomError::InvalidReportToken), "{err:?}");
}

#[sqlx::test]
async fn migration_0003_preserves_phase0_self_typed_rows(pool: PgPool) {
    const M1: &str = include_str!("../../../migrations/0001_rooms.sql");
    const M2: &str = include_str!("../../../migrations/0002_interest.sql");
    const M3: &str = include_str!("../../../migrations/0003_verified_rooms.sql");
    sqlx::raw_sql(M1).execute(&pool).await.unwrap();
    sqlx::raw_sql(M2).execute(&pool).await.unwrap();

    let opened_id = Uuid::new_v4();
    let waiting_id = Uuid::new_v4();
    let expired_id = Uuid::new_v4();
    let key_check = vec![0u8; 28];
    sqlx::query(
        "INSERT INTO rooms (id, status, base_level, modules, key_check, shared_report)
         VALUES ($1, 'OPENED', 'SELF_TYPED', '{}', $4, '{\"tier\":\"STABLE\"}'::jsonb),
                ($2, 'WAITING_FOR_PARTNER', 'SELF_TYPED', '{}', $4, NULL),
                ($3, 'EXPIRED', 'SELF_TYPED', '{}', $4, NULL)",
    )
    .bind(opened_id)
    .bind(waiting_id)
    .bind(expired_id)
    .bind(&key_check)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO sealed_inputs (room_id, partner, nonce, ciphertext)
         VALUES ($1, 'a', $2, $3)",
    )
    .bind(waiting_id)
    .bind(vec![1u8; 12])
    .bind(vec![2u8; 32])
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO room_events (room_id, event, from_status, to_status)
         VALUES ($1, 'SECOND_SUBMITTED', 'WAITING_FOR_PARTNER', 'OPENED')",
    )
    .bind(opened_id)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::raw_sql(M3).execute(&pool).await.unwrap();

    let (opened_at_set, checks_len): (bool, i32) = sqlx::query_as(
        "SELECT opened_at IS NOT NULL, cardinality(checks) FROM rooms WHERE id = $1",
    )
    .bind(opened_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(opened_at_set);
    assert_eq!(checks_len, 0);

    let sealed_partner: String =
        sqlx::query_scalar("SELECT partner FROM sealed_inputs WHERE room_id = $1")
            .bind(waiting_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sealed_partner, "a");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn expired_cross_room_report_token_is_rejected_before_expiry_or_refresh(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(1));
    let store = make_store(pool.clone(), enclave.clone());
    let level = VerificationLevel::verified_all_checks();

    let open_room = async || {
        let inv = store.create(&level).await.unwrap();
        pay_room(&pool, inv.room_id).await;
        let pa = enclave
            .mint_token(
                inv.room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "steady",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let pb = enclave
            .mint_token(
                inv.room_id,
                Partner::B,
                VerifiedLevel::all_checks(),
                "rising",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        store
            .submit(
                inv.room_id,
                Partner::A,
                &inv.token_a,
                &inv.key,
                &Submission::verified(pa),
            )
            .await
            .unwrap();
        store
            .submit(
                inv.room_id,
                Partner::B,
                &inv.token_b,
                &inv.key,
                &Submission::verified(pb),
            )
            .await
            .unwrap();
        inv.room_id
    };

    let r1 = open_room().await;
    let r2 = open_room().await;
    let token_r1: String = sqlx::query_scalar("SELECT report_token FROM rooms WHERE id = $1")
        .bind(r1.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET report_token = $2 WHERE id = $1")
        .bind(r2.0)
        .bind(&token_r1)
        .execute(&pool)
        .await
        .unwrap();

    let later = OffsetDateTime::now_utc() + time::Duration::seconds(2);
    assert!(matches!(
        store.read_report(r2, later).await,
        Err(RoomError::InvalidReportToken)
    ));
    assert!(matches!(
        store.refresh_report(r2, later).await,
        Err(RoomError::InvalidReportToken)
    ));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn disclose_and_reverify_on_already_expired_room_return_410_expired(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let s = spawn_http(pool.clone(), enclave.clone()).await;
    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = RoomId(Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap());
    pay_room(&pool, room_id).await;
    let a = created["token_a"].as_str().unwrap().to_owned();
    let b = created["token_b"].as_str().unwrap().to_owned();
    let k = created["key"].as_str().unwrap().to_owned();

    let pt_a = enclave
        .mint_token(
            room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let pt_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "local-tax",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    s.send(
        "POST",
        &format!("/api/r/{a}/submit"),
        Some(&json!({ "key": k, "partner_token": pt_a.as_str() })),
    )
    .await;
    s.send(
        "POST",
        &format!("/api/r/{b}/submit"),
        Some(&json!({ "key": k, "partner_token": pt_b.as_str() })),
    )
    .await;

    sqlx::query(
        "UPDATE rooms
         SET created_at = created_at - interval '8 days',
             paid_at = paid_at - interval '8 days'
         WHERE id = $1",
    )
    .bind(room_id.0)
    .execute(&pool)
    .await
    .unwrap();
    let store = make_store(pool.clone(), enclave.clone());
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    let disc = s
        .send(
            "POST",
            &format!("/api/r/{b}/disclose"),
            Some(&json!({ "key": k })),
        )
        .await;
    assert_eq!(
        (disc.status, disc.json()),
        (410, json!({ "error": "expired" }))
    );

    let fresh_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let rev = s
        .send(
            "POST",
            &format!("/api/r/{b}/reverify"),
            Some(&json!({ "key": k, "partner_token": fresh_b.as_str() })),
        )
        .await;
    assert_eq!(
        (rev.status, rev.json()),
        (410, json!({ "error": "expired" }))
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn sweep_retention_clears_orphaned_participant_private_results(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let store = make_store(pool.clone(), enclave.clone());
    let invite = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    pay_room(&pool, invite.room_id).await;
    let pa = enclave
        .mint_token(
            invite.room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let pb = enclave
        .mint_token(
            invite.room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    store
        .submit(
            invite.room_id,
            Partner::A,
            &invite.token_a,
            &invite.key,
            &Submission::verified(pa),
        )
        .await
        .unwrap();
    store
        .submit(
            invite.room_id,
            Partner::B,
            &invite.token_b,
            &invite.key,
            &Submission::verified(pb),
        )
        .await
        .unwrap();

    sqlx::query(
        "UPDATE rooms SET report_token = NULL, opened_at = opened_at - interval '8 days' WHERE id = $1",
    )
    .bind(invite.room_id.0)
    .execute(&pool)
    .await
    .unwrap();

    let swept = store
        .sweep_retention(OffsetDateTime::now_utc(), time::Duration::days(7))
        .await
        .unwrap();
    assert_eq!(swept, 1);
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM participants WHERE room_id = $1 AND sealed_private IS NOT NULL",
    )
    .bind(invite.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_first_submits_do_not_overwrite_accepted_partner_token(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let s = spawn_http(pool.clone(), enclave.clone()).await;

    for _ in 0..5 {
        let created = s
            .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
            .await
            .json();
        let room_id = RoomId(Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap());
        pay_room(&pool, room_id).await;
        let a = created["token_a"].as_str().unwrap().to_owned();
        let b = created["token_b"].as_str().unwrap().to_owned();
        let k = created["key"].as_str().unwrap().to_owned();

        let flagged_a = enclave
            .mint_token(
                room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "local-tax",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let clean_a = enclave
            .mint_token(
                room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "steady",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let clean_b = enclave
            .mint_token(
                room_id,
                Partner::B,
                VerifiedLevel::all_checks(),
                "rising",
                DisclosureChoice::Hold,
                3600,
            )
            .await;

        let path_a = format!("/api/r/{a}/submit");
        let body_flagged = json!({ "key": k, "partner_token": flagged_a.as_str() });
        let body_clean = json!({ "key": k, "partner_token": clean_a.as_str() });
        let (r_flagged, r_clean) = tokio::join!(
            s.send("POST", &path_a, Some(&body_flagged)),
            s.send("POST", &path_a, Some(&body_clean)),
        );
        let (flagged_won, clean_won) = (r_flagged.status == 200, r_clean.status == 200);
        assert_ne!(flagged_won, clean_won);
        let loser = if flagged_won { &r_clean } else { &r_flagged };
        assert_eq!(
            (loser.status, loser.json()),
            (409, json!({ "error": "already_submitted" }))
        );

        let after_b = s
            .send(
                "POST",
                &format!("/api/r/{b}/submit"),
                Some(&json!({ "key": k, "partner_token": clean_b.as_str() })),
            )
            .await;
        assert_eq!(after_b.status, 200);
        let expected_to = if flagged_won { "HELD" } else { "OPENED" };
        assert_eq!(after_b.json()["to"], json!(expected_to));
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn disclose_and_reverify_on_opened_room_return_409_closed(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let s = spawn_http(pool.clone(), enclave.clone()).await;
    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = RoomId(Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap());
    pay_room(&pool, room_id).await;
    let a = created["token_a"].as_str().unwrap().to_owned();
    let b = created["token_b"].as_str().unwrap().to_owned();
    let k = created["key"].as_str().unwrap().to_owned();

    let pt_a = enclave
        .mint_token(
            room_id,
            Partner::A,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let pt_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "rising",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{a}/submit"),
            Some(&json!({ "key": k, "partner_token": pt_a.as_str() })),
        )
        .await
        .status,
        200
    );
    let opened = s
        .send(
            "POST",
            &format!("/api/r/{b}/submit"),
            Some(&json!({ "key": k, "partner_token": pt_b.as_str() })),
        )
        .await;
    assert_eq!(
        (opened.status, opened.json()["to"].as_str()),
        (200, Some("OPENED"))
    );

    let disc = s
        .send(
            "POST",
            &format!("/api/r/{b}/disclose"),
            Some(&json!({ "key": k })),
        )
        .await;
    assert_eq!(
        (disc.status, disc.json()),
        (409, json!({ "error": "closed" }))
    );

    let fresh_b = enclave
        .mint_token(
            room_id,
            Partner::B,
            VerifiedLevel::all_checks(),
            "steady",
            DisclosureChoice::Hold,
            3600,
        )
        .await;
    let rev = s
        .send(
            "POST",
            &format!("/api/r/{b}/reverify"),
            Some(&json!({ "key": k, "partner_token": fresh_b.as_str() })),
        )
        .await;
    assert_eq!(
        (rev.status, rev.json()),
        (409, json!({ "error": "closed" }))
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn held_room_records_same_client_on_second_submitted(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new(3600));
    let s = spawn_http(pool.clone(), enclave.clone()).await;

    for (cookie_a, cookie_b, expected) in [
        (
            "0123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcdef",
            Some(true),
        ),
        (
            "0123456789abcdef0123456789abcdef",
            "fedcba9876543210fedcba9876543210",
            Some(false),
        ),
    ] {
        let created = s
            .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
            .await
            .json();
        let room_id = RoomId(Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap());
        pay_room(&pool, room_id).await;
        let a = created["token_a"].as_str().unwrap().to_owned();
        let b = created["token_b"].as_str().unwrap().to_owned();
        let k = created["key"].as_str().unwrap().to_owned();

        let pt_a = enclave
            .mint_token(
                room_id,
                Partner::A,
                VerifiedLevel::all_checks(),
                "steady",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        let pt_b = enclave
            .mint_token(
                room_id,
                Partner::B,
                VerifiedLevel::all_checks(),
                "local-tax",
                DisclosureChoice::Hold,
                3600,
            )
            .await;
        assert_eq!(
            s.send_with(
                "POST",
                &format!("/api/r/{a}/submit"),
                Some(&json!({ "key": k, "partner_token": pt_a.as_str() })),
                &format!("Cookie: vc_client={cookie_a}\r\n"),
            )
            .await
            .status,
            200
        );
        let held = s
            .send_with(
                "POST",
                &format!("/api/r/{b}/submit"),
                Some(&json!({ "key": k, "partner_token": pt_b.as_str() })),
                &format!("Cookie: vc_client={cookie_b}\r\n"),
            )
            .await;
        assert_eq!(
            (held.status, held.json()["to"].as_str()),
            (200, Some("HELD"))
        );

        let recorded: Option<bool> = sqlx::query_scalar(
            "SELECT same_client FROM room_events
             WHERE room_id = $1 AND event = 'SECOND_SUBMITTED'",
        )
        .bind(room_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recorded, expected);
    }
}
