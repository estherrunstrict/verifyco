use std::io::Write;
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
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::payments::confirm::{
    ConfirmError, ConfirmInput, Confirmed, WebhookOutcome, confirm_payment, process_webhook,
};
use verify::payments::fake::{
    DEFAULT_FAULT_CODE, FakeGateway, WEBHOOK_SIGNATURE_HEADER, sign_webhook,
};
use verify::payments::gateway::{
    CancelRequest, Cancellation, ConfirmRequest, Confirmation, GatewayError, GatewayPayment,
    PaymentGateway, PaymentId, PaymentStatus, WebhookAuthError, refund_idempotency_key,
};
use verify::payments::refund::{
    RefundPolicy, RetryOutcome, list_payments, retry_refund, sweep_due,
};
use verify::rooms::{
    DispatchCompute, EngineCompute, Partner, RoomId, RoomStatus, RoomStore, Submission,
    VerificationLevel,
};

const PRICE: i64 = 9_900;
const SECRET: &str = "test-webhook-secret";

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
            .with_max_level(tracing::Level::ERROR)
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

struct InProcessEnclave {
    ring: KeyRing,
    pinned: PinnedKey,
    table: PercentileTable,
    provider: FakeProvider,
}

impl InProcessEnclave {
    fn new() -> Self {
        let keys = EnclaveKeys::ephemeral();
        let pinned = PinnedKey::from_verifying_key(keys.verifying_key());
        Self {
            ring: KeyRing::single(keys),
            pinned,
            table: table(),
            provider: FakeProvider::new(),
        }
    }

    async fn mint_token(&self, room_id: RoomId, partner: Partner, persona: &str) -> PartnerToken {
        let level = VerifiedLevel::all_checks();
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
            to_verified_input(scrape, answers, NetAssets::new(150_000_000).unwrap()).unwrap();
        let coarse = CoarseInput::from_verified(verified, &level.checks).unwrap();
        let now = UnixSeconds::now();
        let header = PartnerHeader {
            version: TOKEN_VERSION,
            room_id: enclave::RoomId::from_bytes(*room_id.0.as_bytes()),
            partner: partner.to_enclave(),
            level,
            years_used: coarse.years_used(),
            issued_at: now,
            expires_at: UnixSeconds(now.0 + 3600),
        };
        PartnerToken::seal(self.ring.active(), &header, &coarse, DisclosureChoice::Hold).unwrap()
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
            combine(
                &self.ring,
                &self.table,
                &input.token_a,
                &input.token_b,
                input.disclosures,
                3600,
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
            refresh(&self.ring, token, 3600, UnixSeconds::now()).map_err(|err| {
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

fn make_store(pool: PgPool, enclave: Option<Arc<InProcessEnclave>>) -> RoomStore {
    let enclave_dyn = enclave.map(|e| e as Arc<dyn EnclaveClient>);
    let compute = Arc::new(DispatchCompute::new(
        Arc::new(EngineCompute::new(table())),
        enclave_dyn,
    ));
    RoomStore::new(pool, compute)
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

async fn spawn_http(pool: PgPool, enclave: Option<Arc<InProcessEnclave>>) -> TestServer {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), SECRET));
    let app = verify::http::app_with_services(
        pool,
        table(),
        enclave.map(|e| e as Arc<dyn EnclaveClient>),
        CheckKind::ALL.into_iter().collect(),
        gateway,
        PRICE,
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer { addr }
}

impl TestServer {
    async fn raw(
        &self,
        method: &str,
        path: &str,
        content_type: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> Reply {
        let mut stream = TcpStream::connect(self.addr).await.unwrap();
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in extra_headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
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

    async fn json_req(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let bytes = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        self.raw(method, path, "application/json", &[], &bytes)
            .await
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

async fn ok_cancel_count(pool: &PgPool, payment_key: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM fake_gateway_calls
         WHERE operation = 'cancel' AND outcome = 'ok' AND payment_key = $1",
    )
    .bind(payment_key)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn checkout_page_and_form_confirm_move_room_to_created_and_invite(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new());
    let s = spawn_http(pool.clone(), Some(enclave)).await;

    let created = s
        .json_req("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await;
    assert_eq!(created.status, 201);
    let room = created.json();
    let room_id = Uuid::parse_str(room["room_id"].as_str().unwrap()).unwrap();
    let tok_a = room["token_a"].as_str().unwrap();
    let tok_b = room["token_b"].as_str().unwrap();
    assert_eq!(room["status"], json!("PENDING_PAYMENT"));
    assert_eq!(room["checkout_path"], json!(format!("/r/{tok_a}/checkout")));

    let b_checkout = s
        .raw(
            "GET",
            &format!("/r/{tok_b}/checkout"),
            "text/plain",
            &[],
            b"",
        )
        .await;
    assert_eq!(b_checkout.status, 404);

    let page = s
        .raw(
            "GET",
            &format!("/r/{tok_a}/checkout"),
            "text/plain",
            &[],
            b"",
        )
        .await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("9,900원"));
    assert!(page.body.contains("2인 커플 패키지 (1인당 4,950원)"));
    assert!(
        page.body
            .contains("인증 전 전액 · 1인 완료 후 미참여 시 4,000원 자동 환불")
    );
    assert!(page.body.contains(">결제</button>"));
    for forbidden in ["검증", "자산 확인", "탈락", "연체", "카드론", "현금서비스"]
    {
        assert!(
            !page.body.contains(forbidden),
            "checkout leaked forbidden copy {forbidden}"
        );
    }

    let form_body =
        format!("room_id={room_id}&payment_key=pk-checkout-1&amount_won={PRICE}&token={tok_a}");
    let paid = s
        .raw(
            "POST",
            "/api/pay/confirm",
            "application/x-www-form-urlencoded",
            &[],
            form_body.as_bytes(),
        )
        .await;
    assert_eq!(paid.status, 303);
    assert_eq!(
        paid.header("location"),
        Some(format!("/r/{tok_a}").as_str())
    );

    let consent = s
        .raw("GET", &format!("/r/{tok_a}"), "text/plain", &[], b"")
        .await;
    assert_eq!(consent.status, 200);
    assert!(consent.body.contains("data-page=\"consent\""));

    let early_invite = s
        .raw("GET", &format!("/r/{tok_a}/invite"), "text/plain", &[], b"")
        .await;
    assert_eq!(early_invite.status, 303);
    assert_eq!(
        early_invite.header("location"),
        Some(format!("/r/{tok_a}").as_str())
    );

    let (status, paid_at_set): (String, bool) =
        sqlx::query_as("SELECT status, paid_at IS NOT NULL FROM rooms WHERE id = $1")
            .bind(room_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "CREATED");
    assert!(paid_at_set);

    let events: Vec<String> =
        sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
            .bind(room_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(events, ["ROOM_CREATED", "PAYMENT_CONFIRMED"]);

    let rows = list_payments(&pool, false).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, PaymentStatus::Confirmed);
    assert_eq!(rows[0].amount_won, PRICE);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn confirm_checks_amount_key_ownership_double_confirm_and_late_confirm(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let self_room = store
        .create(&VerificationLevel::self_typed())
        .await
        .unwrap();
    let err = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: self_room.room_id,
            payment_key: "pk-self".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ConfirmError::NotPayable));

    let verified = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let bad_amount = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: verified.room_id,
            payment_key: "pk-bad-amt".into(),
            amount_won: 100,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        bad_amount,
        ConfirmError::AmountMismatch {
            expected: PRICE,
            requested: 100
        }
    ));

    let first = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: verified.room_id,
            payment_key: "pk-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();
    let Confirmed::Paid { payment_id: id1 } = first else {
        panic!("expected Paid, got {first:?}");
    };

    let replay = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: verified.room_id,
            payment_key: "pk-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();
    assert_eq!(replay, Confirmed::AlreadyPaid { payment_id: id1 });

    let other_room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let key_mismatch = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: other_room.room_id,
            payment_key: "pk-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(key_mismatch, ConfirmError::PaymentKeyMismatch));

    let second = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: verified.room_id,
            payment_key: "pk-2".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            second,
            ConfirmError::DuplicateRefunded {
                status: PaymentStatus::Refunded,
                ..
            }
        ),
        "{second:?}"
    );
    assert_eq!(ok_cancel_count(&pool, "pk-2").await, 1);

    let statuses: Vec<(String, String)> = sqlx::query_as(
        "SELECT payment_key, status FROM payments WHERE room_id = $1 ORDER BY payment_key",
    )
    .bind(verified.room_id.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        statuses,
        vec![
            ("pk-1".to_owned(), "CONFIRMED".to_owned()),
            ("pk-2".to_owned(), "REFUNDED".to_owned()),
        ]
    );

    sqlx::query("UPDATE rooms SET created_at = created_at - interval '8 days' WHERE id = $1")
        .bind(other_room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );
    let unpaid_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payments WHERE room_id = $1")
        .bind(other_room.room_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(unpaid_rows, 0);

    let late = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: other_room.room_id,
            payment_key: "pk-late".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            late,
            ConfirmError::ExpiredRefunded {
                status: PaymentStatus::Refunded,
                ..
            }
        ),
        "{late:?}"
    );
    assert_eq!(ok_cancel_count(&pool, "pk-late").await, 1);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn webhook_replay_and_invalid_signature_and_gateway_fetch_authority(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let s = spawn_http(pool.clone(), None).await;
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    gateway
        .confirm(ConfirmRequest {
            room_id: room.room_id,
            payment_key: "pk-wh-1".into(),
            amount_won: PRICE,
        })
        .await
        .unwrap();

    let payload = serde_json::to_vec(&json!({
        "event_id": "evt-replay-1",
        "payment_key": "pk-wh-1",
        "status": "CANCELED"
    }))
    .unwrap();

    let bad_sig = s
        .raw(
            "POST",
            "/api/pay/webhook",
            "application/json",
            &[(WEBHOOK_SIGNATURE_HEADER, "0000")],
            &payload,
        )
        .await;
    assert_eq!(bad_sig.status, 401);
    let wh_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM payment_webhooks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(wh_rows, 0);
    assert_eq!(
        store.show(room.room_id).await.unwrap().unwrap().status,
        RoomStatus::PendingPayment
    );

    let sig = sign_webhook(SECRET, &payload);
    for i in 0..5 {
        let reply = s
            .raw(
                "POST",
                "/api/pay/webhook",
                "application/json",
                &[(WEBHOOK_SIGNATURE_HEADER, sig.as_str())],
                &payload,
            )
            .await;
        assert_eq!(reply.status, 200, "delivery #{i}: {}", reply.body);
        if i == 0 {
            assert_eq!(reply.json()["status"], json!("ok"));
        } else {
            assert_eq!(reply.json()["status"], json!("duplicate"));
        }
    }

    let wh_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM payment_webhooks WHERE event_id = 'evt-replay-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(wh_rows, 1);
    let payment_status: String =
        sqlx::query_scalar("SELECT status FROM payments WHERE payment_key = 'pk-wh-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(payment_status, "CONFIRMED");
    assert_eq!(
        store.show(room.room_id).await.unwrap().unwrap().status,
        RoomStatus::Created
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn repeated_cancel_under_one_idempotency_key_logs_once(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let gateway = FakeGateway::new(pool.clone(), SECRET);
    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let payment_id = PaymentId(Uuid::new_v4());
    let key = refund_idempotency_key(payment_id);

    for _ in 0..4 {
        gateway
            .cancel(CancelRequest {
                room_id: room.room_id,
                payment_key: "pk-idem".into(),
                amount_won: PRICE,
                idempotency_key: key.clone(),
            })
            .await
            .unwrap();
    }
    assert_eq!(ok_cancel_count(&pool, "pk-idem").await, 1);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn expiry_sets_refund_due_in_same_tx_counts_from_paid_at_and_handles_held(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new());
    let store = make_store(pool.clone(), Some(enclave.clone()));
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET created_at = created_at - interval '6 days' WHERE id = $1")
        .bind(room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room.room_id,
            payment_key: "pk-ttl-paid".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();

    sqlx::query("UPDATE rooms SET created_at = created_at - interval '2 days' WHERE id = $1")
        .bind(room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        0
    );

    let tok_a = enclave.mint_token(room.room_id, Partner::A, "steady").await;
    let tok_b = enclave
        .mint_token(room.room_id, Partner::B, "local-tax")
        .await;
    store
        .submit(
            room.room_id,
            Partner::A,
            &room.token_a,
            &room.key,
            &Submission::verified(tok_a),
        )
        .await
        .unwrap();
    let held = store
        .submit(
            room.room_id,
            Partner::B,
            &room.token_b,
            &room.key,
            &Submission::verified(tok_b),
        )
        .await
        .unwrap();
    assert_eq!(held.to, RoomStatus::Held);

    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '7 days' WHERE id = $1")
        .bind(room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    let (room_status, pay_status): (String, String) = sqlx::query_as(
        "SELECT r.status, p.status
         FROM rooms r JOIN payments p ON p.room_id = r.id
         WHERE r.id = $1",
    )
    .bind(room.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (room_status.as_str(), pay_status.as_str()),
        ("EXPIRED", "REFUND_DUE")
    );

    let report = sweep_due(
        &pool,
        &gateway,
        &RefundPolicy::with_backoff(Duration::ZERO),
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!((report.refunded, report.failed), (1, 0));
    assert_eq!(ok_cancel_count(&pool, "pk-ttl-paid").await, 1);

    let events: Vec<String> =
        sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
            .bind(room.room_id.0)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(events.last().map(String::as_str), Some("REFUNDED"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn fault_path_reaches_refund_failed_after_five_attempts_and_retry_recovers(pool: PgPool) {
    capture_logs();
    let store = make_store(pool.clone(), None);
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let Confirmed::Paid { payment_id } = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room.room_id,
            payment_key: "pk-fault-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap() else {
        panic!("expected Paid");
    };

    FakeGateway::set_cancel_fault(&pool, true, None, "PG_DOWN")
        .await
        .unwrap();
    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '7 days' WHERE id = $1")
        .bind(room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    let report = sweep_due(
        &pool,
        &gateway,
        &RefundPolicy::with_backoff(Duration::ZERO),
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!((report.refunded, report.failed), (0, 1));

    let failed = list_payments(&pool, true).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].id, payment_id);
    assert_eq!(failed[0].status, PaymentStatus::RefundFailed);
    assert_eq!(failed[0].attempts, 5);
    assert_eq!(failed[0].last_error_code.as_deref(), Some("PG_DOWN"));

    let expected_log = format!("refund failed payment={} code=PG_DOWN", payment_id.0);
    assert!(logs().contains(&expected_log), "logs: {}", logs());

    FakeGateway::set_cancel_fault(&pool, false, None, DEFAULT_FAULT_CODE)
        .await
        .unwrap();
    let retried = retry_refund(&pool, &gateway, payment_id, OffsetDateTime::now_utc())
        .await
        .unwrap();
    assert_eq!(retried, RetryOutcome::Refunded { attempts: 6 });
    assert!(list_payments(&pool, true).await.unwrap().is_empty());
    assert_eq!(ok_cancel_count(&pool, "pk-fault-1").await, 1);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_sweeps_cancel_a_due_refund_once(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let gateway_a = FakeGateway::new(pool.clone(), SECRET);
    let gateway_b = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    confirm_payment(
        &pool,
        &gateway_a,
        PRICE,
        ConfirmInput {
            room_id: room.room_id,
            payment_key: "pk-conc-sweep".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();

    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '7 days' WHERE id = $1")
        .bind(room.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    store.expire_due(OffsetDateTime::now_utc()).await.unwrap();

    let policy = RefundPolicy::with_backoff(Duration::ZERO);
    let now = OffsetDateTime::now_utc();
    let (r1, r2) = tokio::join!(
        sweep_due(&pool, &gateway_a, &policy, now),
        sweep_due(&pool, &gateway_b, &policy, now),
    );
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    assert_eq!(r1.refunded + r2.refunded, 1);
    assert_eq!(r1.failed + r2.failed, 0);
    assert_eq!(ok_cancel_count(&pool, "pk-conc-sweep").await, 1);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_confirms_leave_one_confirmed_and_one_refunded(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let gw1 = FakeGateway::new(pool.clone(), SECRET);
    let gw2 = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let (r1, r2) = tokio::join!(
        confirm_payment(
            &pool,
            &gw1,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: "pk-race-1".into(),
                amount_won: PRICE,
            },
        ),
        confirm_payment(
            &pool,
            &gw2,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: "pk-race-2".into(),
                amount_won: PRICE,
            },
        ),
    );
    let (ok_count, dup_count) = match (r1, r2) {
        (Ok(Confirmed::Paid { .. }), Err(ConfirmError::DuplicateRefunded { .. }))
        | (Err(ConfirmError::DuplicateRefunded { .. }), Ok(Confirmed::Paid { .. })) => (1, 1),
        other => panic!("expected one Paid and one DuplicateRefunded, got {other:?}"),
    };
    assert_eq!((ok_count, dup_count), (1, 1));

    let confirmed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payments WHERE room_id = $1 AND status = 'CONFIRMED'",
    )
    .bind(room.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    let refunded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM payments WHERE room_id = $1 AND status = 'REFUNDED'",
    )
    .bind(room.room_id.0)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((confirmed, refunded), (1, 1));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn payments_table_has_no_payer_pii_columns(pool: PgPool) {
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name
         FROM information_schema.columns
         WHERE table_schema = 'public' AND table_name = 'payments'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!columns.is_empty());
    for col in &columns {
        let lower = col.to_ascii_lowercase();
        for forbidden in [
            "name", "email", "phone", "card", "payer", "customer", "user",
        ] {
            assert!(
                !lower.contains(forbidden),
                "payments column {col} looks like PII ({forbidden})"
            );
        }
    }
}

#[sqlx::test]
async fn migration_0004_preserves_existing_self_typed_and_verified_rows(pool: PgPool) {
    const M1: &str = include_str!("../../../migrations/0001_rooms.sql");
    const M2: &str = include_str!("../../../migrations/0002_interest.sql");
    const M3: &str = include_str!("../../../migrations/0003_verified_rooms.sql");
    const M4: &str = include_str!("../../../migrations/0004_payments.sql");
    sqlx::raw_sql(M1).execute(&pool).await.unwrap();
    sqlx::raw_sql(M2).execute(&pool).await.unwrap();
    sqlx::raw_sql(M3).execute(&pool).await.unwrap();

    let self_id = Uuid::new_v4();
    let verified_id = Uuid::new_v4();
    let key_check = vec![0u8; 28];
    sqlx::query(
        "INSERT INTO rooms (id, status, base_level, checks, modules, key_check)
         VALUES ($1, 'CREATED', 'SELF_TYPED', '{}', '{}', $3),
                ($2, 'WAITING_FOR_PARTNER', 'VERIFIED', ARRAY['national_tax'], '{}', $3)",
    )
    .bind(self_id)
    .bind(verified_id)
    .bind(&key_check)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::raw_sql(M4).execute(&pool).await.unwrap();

    let self_paid_at: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT paid_at FROM rooms WHERE id = $1")
            .bind(self_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(self_paid_at.is_none());

    let verified_paid_at: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT paid_at FROM rooms WHERE id = $1")
            .bind(verified_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(verified_paid_at.is_some());
}

struct BarrierGateway {
    inner: FakeGateway,
    confirm_barrier: Option<Arc<tokio::sync::Barrier>>,
    cancel_barrier: Option<Arc<tokio::sync::Barrier>>,
    fetch_barrier: Option<Arc<tokio::sync::Barrier>>,
}

impl PaymentGateway for BarrierGateway {
    fn provider_name(&self) -> &'static str {
        self.inner.provider_name()
    }

    fn confirm(
        &self,
        request: ConfirmRequest,
    ) -> verify::payments::gateway::BoxFuture<'_, Result<Confirmation, GatewayError>> {
        Box::pin(async move {
            let res = self.inner.confirm(request).await?;
            if let Some(barrier) = &self.confirm_barrier {
                barrier.wait().await;
            }
            Ok(res)
        })
    }

    fn cancel(
        &self,
        request: CancelRequest,
    ) -> verify::payments::gateway::BoxFuture<'_, Result<Cancellation, GatewayError>> {
        Box::pin(async move {
            let res = self.inner.cancel(request).await?;
            if let Some(barrier) = &self.cancel_barrier {
                barrier.wait().await;
            }
            Ok(res)
        })
    }

    fn fetch(
        &self,
        payment_key: &str,
    ) -> verify::payments::gateway::BoxFuture<'_, Result<GatewayPayment, GatewayError>> {
        let key = payment_key.to_owned();
        Box::pin(async move {
            let res = self.inner.fetch(&key).await?;
            if let Some(barrier) = &self.fetch_barrier {
                barrier.wait().await;
            }
            Ok(res)
        })
    }

    fn verify_webhook(&self, signature: Option<&str>, body: &[u8]) -> Result<(), WebhookAuthError> {
        self.inner.verify_webhook(signature, body)
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_same_key_confirms_return_paid_and_already_paid_with_zero_cancels(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let gw = BarrierGateway {
        inner: FakeGateway::new(pool.clone(), SECRET),
        confirm_barrier: Some(Arc::new(tokio::sync::Barrier::new(2))),
        cancel_barrier: None,
        fetch_barrier: None,
    };

    let (r1, r2) = tokio::join!(
        confirm_payment(
            &pool,
            &gw,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: "pk-same-race".into(),
                amount_won: PRICE,
            },
        ),
        confirm_payment(
            &pool,
            &gw,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: "pk-same-race".into(),
                amount_won: PRICE,
            },
        ),
    );
    let (id1, id2) = match (r1, r2) {
        (Ok(Confirmed::Paid { payment_id: a }), Ok(Confirmed::AlreadyPaid { payment_id: b }))
        | (Ok(Confirmed::AlreadyPaid { payment_id: a }), Ok(Confirmed::Paid { payment_id: b })) => {
            (a, b)
        }
        other => panic!("expected one Paid and one AlreadyPaid, got {other:?}"),
    };
    assert_eq!(id1, id2);

    let rows: Vec<(String,)> = sqlx::query_as("SELECT status FROM payments WHERE room_id = $1")
        .bind(room.room_id.0)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows, vec![("CONFIRMED".to_owned(),)]);
    assert_eq!(ok_cancel_count(&pool, "pk-same-race").await, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_confirm_and_done_webhook_for_same_key_succeed_once_with_zero_cancels(
    pool: PgPool,
) {
    let store = make_store(pool.clone(), None);
    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let seed_gw = FakeGateway::new(pool.clone(), SECRET);
    seed_gw
        .confirm(ConfirmRequest {
            room_id: room.room_id,
            payment_key: "pk-confirm-wh-race".into(),
            amount_won: PRICE,
        })
        .await
        .unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let gw = BarrierGateway {
        inner: FakeGateway::new(pool.clone(), SECRET),
        confirm_barrier: Some(barrier.clone()),
        cancel_barrier: None,
        fetch_barrier: Some(barrier),
    };
    let payload = serde_json::to_vec(&json!({
        "event_id": "evt-confirm-wh-race",
        "payment_key": "pk-confirm-wh-race",
    }))
    .unwrap();
    let sig = sign_webhook(SECRET, &payload);

    let (confirm_res, webhook_res) = tokio::join!(
        confirm_payment(
            &pool,
            &gw,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: "pk-confirm-wh-race".into(),
                amount_won: PRICE,
            },
        ),
        process_webhook(&pool, &gw, PRICE, Some(sig.as_str()), &payload),
    );
    assert!(
        matches!(
            confirm_res,
            Ok(Confirmed::Paid { .. } | Confirmed::AlreadyPaid { .. })
        ),
        "unexpected confirm result: {confirm_res:?}"
    );
    assert_eq!(webhook_res.unwrap(), WebhookOutcome::Processed);

    let rows: Vec<(String,)> = sqlx::query_as("SELECT status FROM payments WHERE room_id = $1")
        .bind(room.room_id.0)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(rows, vec![("CONFIRMED".to_owned(),)]);
    assert_eq!(
        store.show(room.room_id).await.unwrap().unwrap().status,
        RoomStatus::Created
    );
    assert_eq!(ok_cancel_count(&pool, "pk-confirm-wh-race").await, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_same_key_confirms_across_two_rooms_return_paid_and_key_mismatch(pool: PgPool) {
    let store = make_store(pool.clone(), None);

    for i in 0..5 {
        let room_a = store
            .create(&VerificationLevel::verified_all_checks())
            .await
            .unwrap();
        let room_b = store
            .create(&VerificationLevel::verified_all_checks())
            .await
            .unwrap();
        let key = format!("pk-cross-room-race-{i}");
        let gw = BarrierGateway {
            inner: FakeGateway::new(pool.clone(), SECRET),
            confirm_barrier: Some(Arc::new(tokio::sync::Barrier::new(2))),
            cancel_barrier: None,
            fetch_barrier: None,
        };

        let (r_a, r_b) = tokio::join!(
            confirm_payment(
                &pool,
                &gw,
                PRICE,
                ConfirmInput {
                    room_id: room_a.room_id,
                    payment_key: key.clone(),
                    amount_won: PRICE,
                },
            ),
            confirm_payment(
                &pool,
                &gw,
                PRICE,
                ConfirmInput {
                    room_id: room_b.room_id,
                    payment_key: key.clone(),
                    amount_won: PRICE,
                },
            ),
        );
        let (winner, loser) = match (r_a, r_b) {
            (Ok(Confirmed::Paid { .. }), Err(ConfirmError::PaymentKeyMismatch)) => {
                (room_a.room_id, room_b.room_id)
            }
            (Err(ConfirmError::PaymentKeyMismatch), Ok(Confirmed::Paid { .. })) => {
                (room_b.room_id, room_a.room_id)
            }
            other => panic!("iteration {i}: expected Paid + PaymentKeyMismatch, got {other:?}"),
        };

        let rows: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT room_id, status FROM payments WHERE payment_key = $1")
                .bind(&key)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(rows, vec![(winner.0, "CONFIRMED".to_owned())]);
        assert_eq!(
            store.show(winner).await.unwrap().unwrap().status,
            RoomStatus::Created
        );
        assert_eq!(
            store.show(loser).await.unwrap().unwrap().status,
            RoomStatus::PendingPayment
        );
        assert_eq!(ok_cancel_count(&pool, &key).await, 0);
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn sweep_due_preserves_last_error_code_when_attempts_already_reached_max(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let gateway = FakeGateway::new(pool.clone(), SECRET);
    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    let Confirmed::Paid { payment_id } = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room.room_id,
            payment_key: "pk-preserve-code".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap() else {
        panic!("expected Paid");
    };

    sqlx::query(
        "UPDATE payments
         SET status = 'REFUND_DUE', attempts = 5, last_error_code = 'PG_TIMEOUT'
         WHERE id = $1",
    )
    .bind(payment_id.0)
    .execute(&pool)
    .await
    .unwrap();

    let report = sweep_due(
        &pool,
        &gateway,
        &RefundPolicy::with_backoff(Duration::ZERO),
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!((report.refunded, report.failed), (0, 1));

    let failed = list_payments(&pool, true).await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].id, payment_id);
    assert_eq!(failed[0].attempts, 5);
    assert_eq!(failed[0].last_error_code.as_deref(), Some("PG_TIMEOUT"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn canceled_webhook_expires_active_room_deletes_sealed_and_refunds(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new());
    let store = make_store(pool.clone(), Some(enclave.clone()));
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let room = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room.room_id,
            payment_key: "pk-cancel-wh".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();

    let tok_a = enclave.mint_token(room.room_id, Partner::A, "steady").await;
    store
        .submit(
            room.room_id,
            Partner::A,
            &room.token_a,
            &room.key,
            &Submission::verified(tok_a),
        )
        .await
        .unwrap();
    let sealed_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sealed_inputs WHERE room_id = $1")
            .bind(room.room_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sealed_before, 1);

    gateway
        .cancel(CancelRequest {
            room_id: room.room_id,
            payment_key: "pk-cancel-wh".into(),
            amount_won: PRICE,
            idempotency_key: "cancel-pk-cancel-wh".into(),
        })
        .await
        .unwrap();

    let payload = serde_json::to_vec(&json!({
        "event_id": "evt-cancel-wh",
        "payment_key": "pk-cancel-wh",
        "status": "CANCELED"
    }))
    .unwrap();
    let sig = sign_webhook(SECRET, &payload);
    let outcome = process_webhook(&pool, &gateway, PRICE, Some(sig.as_str()), &payload)
        .await
        .unwrap();
    assert_eq!(outcome, WebhookOutcome::Processed);

    assert_eq!(
        store.show(room.room_id).await.unwrap().unwrap().status,
        RoomStatus::Expired
    );
    let sealed_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sealed_inputs WHERE room_id = $1")
            .bind(room.room_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sealed_after, 0);

    let pay_status: String =
        sqlx::query_scalar("SELECT status FROM payments WHERE payment_key = 'pk-cancel-wh'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(pay_status, "REFUNDED");

    let events: Vec<String> =
        sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
            .bind(room.room_id.0)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(events.contains(&"TTL_EXPIRED".to_owned()), "{events:?}");
    assert!(events.contains(&"REFUNDED".to_owned()), "{events:?}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn sweep_due_and_webhook_do_not_deadlock_on_single_connection_pool(pool: PgPool) {
    let db_name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    if let Some((base, _)) = url.rsplit_once('/') {
        url = format!("{base}/{db_name}");
    }
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .connect(&url)
        .await
        .unwrap();

    let store = make_store(single.clone(), None);
    let gateway = FakeGateway::new(single.clone(), SECRET);

    let r1 = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    gateway
        .confirm(ConfirmRequest {
            room_id: r1.room_id,
            payment_key: "pk-single-wh".into(),
            amount_won: PRICE,
        })
        .await
        .unwrap();
    let payload = serde_json::to_vec(&json!({
        "event_id": "evt-single-wh",
        "payment_key": "pk-single-wh",
        "status": "DONE"
    }))
    .unwrap();
    let sig = sign_webhook(SECRET, &payload);
    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        process_webhook(&single, &gateway, PRICE, Some(sig.as_str()), &payload),
    )
    .await
    .expect("webhook deadlocked single-connection pool")
    .unwrap();
    assert_eq!(outcome, WebhookOutcome::Processed);

    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '8 days' WHERE id = $1")
        .bind(r1.room_id.0)
        .execute(&single)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );
    let report = tokio::time::timeout(
        Duration::from_secs(3),
        sweep_due(
            &single,
            &gateway,
            &RefundPolicy::with_backoff(Duration::ZERO),
            OffsetDateTime::now_utc(),
        ),
    )
    .await
    .expect("sweep_due deadlocked single-connection pool")
    .unwrap();
    assert_eq!((report.refunded, report.failed), (1, 0));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn canceled_webhook_for_duplicate_refund_due_or_failed_keeps_active_room_alive(pool: PgPool) {
    let enclave = Arc::new(InProcessEnclave::new());
    let store = make_store(pool.clone(), Some(enclave.clone()));
    let gateway = FakeGateway::new(pool.clone(), SECRET);

    let room_created = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room_created.room_id,
            payment_key: "pk-active-primary-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();
    FakeGateway::set_cancel_fault(&pool, true, None, "PG_DOWN")
        .await
        .unwrap();
    let dup1 = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room_created.room_id,
            payment_key: "pk-active-dup-1".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        dup1,
        ConfirmError::DuplicateRefunded {
            status: PaymentStatus::RefundDue,
            ..
        }
    ));
    FakeGateway::set_cancel_fault(&pool, false, None, DEFAULT_FAULT_CODE)
        .await
        .unwrap();
    gateway
        .cancel(CancelRequest {
            room_id: room_created.room_id,
            payment_key: "pk-active-dup-1".into(),
            amount_won: PRICE,
            idempotency_key: "delayed-wh-dup-1".into(),
        })
        .await
        .unwrap();
    let wh1 = serde_json::to_vec(&json!({
        "event_id": "evt-dup-cancel-1",
        "payment_key": "pk-active-dup-1",
        "status": "CANCELED"
    }))
    .unwrap();
    let sig1 = sign_webhook(SECRET, &wh1);
    assert_eq!(
        process_webhook(&pool, &gateway, PRICE, Some(sig1.as_str()), &wh1)
            .await
            .unwrap(),
        WebhookOutcome::Processed
    );
    assert_eq!(
        store
            .show(room_created.room_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RoomStatus::Created
    );
    let statuses_1: Vec<(String, String)> = sqlx::query_as(
        "SELECT payment_key, status FROM payments WHERE room_id = $1 ORDER BY payment_key",
    )
    .bind(room_created.room_id.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        statuses_1,
        vec![
            ("pk-active-dup-1".to_owned(), "REFUNDED".to_owned()),
            ("pk-active-primary-1".to_owned(), "CONFIRMED".to_owned()),
        ]
    );
    let events_1: Vec<String> =
        sqlx::query_scalar("SELECT event FROM room_events WHERE room_id = $1 ORDER BY id")
            .bind(room_created.room_id.0)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(events_1, vec!["ROOM_CREATED", "PAYMENT_CONFIRMED"]);

    let room_waiting = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room_waiting.room_id,
            payment_key: "pk-active-primary-2".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();
    let tok_a = enclave
        .mint_token(room_waiting.room_id, Partner::A, "steady")
        .await;
    store
        .submit(
            room_waiting.room_id,
            Partner::A,
            &room_waiting.token_a,
            &room_waiting.key,
            &Submission::verified(tok_a),
        )
        .await
        .unwrap();
    FakeGateway::set_cancel_fault(&pool, true, None, "PG_DOWN")
        .await
        .unwrap();
    let dup2 = confirm_payment(
        &pool,
        &gateway,
        PRICE,
        ConfirmInput {
            room_id: room_waiting.room_id,
            payment_key: "pk-active-dup-2".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        dup2,
        ConfirmError::DuplicateRefunded {
            status: PaymentStatus::RefundDue,
            ..
        }
    ));
    let failed_sweep = sweep_due(
        &pool,
        &gateway,
        &RefundPolicy::with_backoff(Duration::ZERO),
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!((failed_sweep.refunded, failed_sweep.failed), (0, 1));
    FakeGateway::set_cancel_fault(&pool, false, None, DEFAULT_FAULT_CODE)
        .await
        .unwrap();
    gateway
        .cancel(CancelRequest {
            room_id: room_waiting.room_id,
            payment_key: "pk-active-dup-2".into(),
            amount_won: PRICE,
            idempotency_key: "delayed-wh-dup-2".into(),
        })
        .await
        .unwrap();
    let wh2 = serde_json::to_vec(&json!({
        "event_id": "evt-dup-cancel-2",
        "payment_key": "pk-active-dup-2",
        "status": "CANCELED"
    }))
    .unwrap();
    let sig2 = sign_webhook(SECRET, &wh2);
    assert_eq!(
        process_webhook(&pool, &gateway, PRICE, Some(sig2.as_str()), &wh2)
            .await
            .unwrap(),
        WebhookOutcome::Processed
    );
    assert_eq!(
        store
            .show(room_waiting.room_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RoomStatus::WaitingForPartner
    );
    let sealed_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sealed_inputs WHERE room_id = $1")
            .bind(room_waiting.room_id.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sealed_count, 1);
    let statuses_2: Vec<(String, String)> = sqlx::query_as(
        "SELECT payment_key, status FROM payments WHERE room_id = $1 ORDER BY payment_key",
    )
    .bind(room_waiting.room_id.0)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        statuses_2,
        vec![
            ("pk-active-dup-2".to_owned(), "REFUNDED".to_owned()),
            ("pk-active-primary-2".to_owned(), "CONFIRMED".to_owned()),
        ]
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_canceled_webhook_and_sweep_due_never_deadlock(pool: PgPool) {
    let store = make_store(pool.clone(), None);
    let seed_gw = FakeGateway::new(pool.clone(), SECRET);
    let policy = RefundPolicy::with_backoff(Duration::ZERO);

    for i in 0..10 {
        let room = store
            .create(&VerificationLevel::verified_all_checks())
            .await
            .unwrap();
        let payment_key = format!("pk-deadlock-race-{i}");
        confirm_payment(
            &pool,
            &seed_gw,
            PRICE,
            ConfirmInput {
                room_id: room.room_id,
                payment_key: payment_key.clone(),
                amount_won: PRICE,
            },
        )
        .await
        .unwrap();

        sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '8 days' WHERE id = $1")
            .bind(room.room_id.0)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
            1
        );

        seed_gw
            .cancel(CancelRequest {
                room_id: room.room_id,
                payment_key: payment_key.clone(),
                amount_won: PRICE,
                idempotency_key: format!("remote-cancel-{i}"),
            })
            .await
            .unwrap();

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let gw = BarrierGateway {
            inner: FakeGateway::new(pool.clone(), SECRET),
            confirm_barrier: None,
            cancel_barrier: Some(barrier.clone()),
            fetch_barrier: Some(barrier),
        };
        let payload = serde_json::to_vec(&json!({
            "event_id": format!("evt-deadlock-race-{i}"),
            "payment_key": payment_key,
            "status": "CANCELED"
        }))
        .unwrap();
        let sig = sign_webhook(SECRET, &payload);
        let now = OffsetDateTime::now_utc();

        let (wh_res, sweep_res) = tokio::join!(
            process_webhook(&pool, &gw, PRICE, Some(sig.as_str()), &payload),
            sweep_due(&pool, &gw, &policy, now),
        );
        assert_eq!(wh_res.unwrap(), WebhookOutcome::Processed);
        let report = sweep_res.unwrap();
        assert!(report.refunded <= 1 && report.failed == 0, "{report:?}");

        let pay_status: String =
            sqlx::query_scalar("SELECT status FROM payments WHERE payment_key = $1")
                .bind(&payment_key)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(pay_status, "REFUNDED");
        assert_eq!(
            store.show(room.room_id).await.unwrap().unwrap().status,
            RoomStatus::Expired
        );
        let refund_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM room_events WHERE room_id = $1 AND event = 'REFUNDED'",
        )
        .bind(room.room_id.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refund_events, 1);
    }
}

#[derive(Default)]
struct MockTossState {
    payments: std::collections::HashMap<String, (String, i64, String)>,
    fail_cancel_500: bool,
    cancel_keys: Vec<String>,
    cancel_amounts: Vec<i64>,
    fetch_calls: usize,
    confirm_calls: usize,
    saw_auth: bool,
}

async fn spawn_mock_toss() -> (String, Arc<Mutex<MockTossState>>) {
    use axum::extract::{Path as AxPath, State as AxState};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};

    let state = Arc::new(Mutex::new(MockTossState::default()));
    let app =
        Router::new()
            .route(
                "/v1/payments/confirm",
                post(
                    |AxState(st): AxState<Arc<Mutex<MockTossState>>>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        let mut guard = st.lock().unwrap();
                        guard.confirm_calls += 1;
                        if headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| v.starts_with("Basic "))
                        {
                            guard.saw_auth = true;
                        }
                        let key = body["paymentKey"].as_str().unwrap_or("").to_owned();
                        let order_id = body["orderId"].as_str().unwrap_or("").to_owned();
                        let amount = body["amount"].as_i64().unwrap_or(0);
                        if guard.payments.contains_key(&key) {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({
                                    "code": "ALREADY_PROCESSED_PAYMENT",
                                    "message": "already processed"
                                })),
                            );
                        }
                        guard
                            .payments
                            .insert(key.clone(), (order_id.clone(), amount, "DONE".into()));
                        (
                            StatusCode::OK,
                            Json(json!({
                                "paymentKey": key,
                                "orderId": order_id,
                                "status": "DONE",
                                "totalAmount": amount
                            })),
                        )
                    },
                ),
            )
            .route(
                "/v1/payments/{key}",
                get(
                    |AxState(st): AxState<Arc<Mutex<MockTossState>>>,
                     AxPath(key): AxPath<String>| async move {
                        let mut guard = st.lock().unwrap();
                        guard.fetch_calls += 1;
                        let Some((order_id, amount, status)) = guard.payments.get(&key).cloned()
                        else {
                            return (
                                StatusCode::NOT_FOUND,
                                Json(json!({ "code": "NOT_FOUND_PAYMENT", "message": "missing" })),
                            );
                        };
                        (
                            StatusCode::OK,
                            Json(json!({
                                "paymentKey": key,
                                "orderId": order_id,
                                "status": status,
                                "totalAmount": amount
                            })),
                        )
                    },
                ),
            )
            .route(
                "/v1/payments/{key}/cancel",
                post(
                    |AxState(st): AxState<Arc<Mutex<MockTossState>>>,
                     AxPath(key): AxPath<String>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        let mut guard = st.lock().unwrap();
                        if let Some(idem) =
                            headers.get("idempotency-key").and_then(|v| v.to_str().ok())
                        {
                            guard.cancel_keys.push(idem.to_owned());
                        }
                        if let Some(amt) = body["cancelAmount"].as_i64() {
                            guard.cancel_amounts.push(amt);
                        }
                        if guard.fail_cancel_500 {
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({
                                    "code": "FAILED_INTERNAL_SYSTEM_PROCESSING",
                                    "message": "boom"
                                })),
                            );
                        }
                        let Some((order_id, amount, status)) = guard.payments.get_mut(&key) else {
                            return (
                                StatusCode::NOT_FOUND,
                                Json(json!({ "code": "NOT_FOUND_PAYMENT", "message": "missing" })),
                            );
                        };
                        if status == "CANCELED" {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({
                                    "code": "ALREADY_CANCELED_PAYMENT",
                                    "message": "already canceled"
                                })),
                            );
                        }
                        let partial = body["cancelAmount"].as_i64().is_some_and(|c| c < *amount);
                        *status = if partial {
                            "PARTIAL_CANCELED".into()
                        } else {
                            "CANCELED".into()
                        };
                        (
                            StatusCode::OK,
                            Json(json!({
                                "paymentKey": key,
                                "orderId": order_id.clone(),
                                "status": "CANCELED",
                                "totalAmount": *amount
                            })),
                        )
                    },
                ),
            )
            .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

async fn spawn_http_with_gateway(
    pool: PgPool,
    enclave: Option<Arc<InProcessEnclave>>,
    gateway: Arc<dyn PaymentGateway>,
) -> TestServer {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = verify::http::app_with_services(
        pool,
        table(),
        enclave.map(|e| e as Arc<dyn EnclaveClient>),
        CheckKind::ALL.into_iter().collect(),
        gateway,
        PRICE,
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    TestServer { addr }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn toss_gateway_checkout_confirm_cancel_5xx_retry_and_webhook(pool: PgPool) {
    use verify::payments::toss::{TossGateway, TossSettings};

    let (mock_url, mock_state) = spawn_mock_toss().await;
    let settings = TossSettings::parse(
        "test_gsk_mock_secret",
        "test_gck_mock_client",
        Some(&mock_url),
    )
    .unwrap();
    let gateway = Arc::new(TossGateway::new(&settings));
    let enclave = Arc::new(InProcessEnclave::new());
    let server =
        spawn_http_with_gateway(pool.clone(), Some(enclave.clone()), gateway.clone()).await;

    // 1. Checkout page renders Toss widget + Toss-scoped CSP; start page keeps strict 'self' CSP.
    let home = server.json_req("GET", "/", None).await;
    assert_eq!(home.status, 200);
    assert!(
        !home
            .header("content-security-policy")
            .unwrap()
            .contains("tosspayments")
    );

    let created = server
        .json_req("POST", "/api/rooms", Some(&json!({"level": "VERIFIED"})))
        .await;
    assert_eq!(created.status, 201);
    let room_json = created.json();
    let token_a = room_json["token_a"].as_str().unwrap();
    let checkout_path = room_json["checkout_path"].as_str().unwrap();
    let room_id: Uuid = sqlx::query_scalar("SELECT id FROM rooms ORDER BY created_at DESC LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();

    let checkout = server.json_req("GET", checkout_path, None).await;
    assert_eq!(checkout.status, 200);
    assert!(
        checkout
            .body
            .contains("https://js.tosspayments.com/v2/standard")
    );
    assert!(checkout.body.contains("test_gck_mock_client"));
    assert!(checkout.body.contains("테스트 결제"));
    let checkout_csp = checkout.header("content-security-policy").unwrap();
    assert!(checkout_csp.contains("https://js.tosspayments.com"));
    assert!(checkout_csp.contains("https://toss.im"));
    assert!(checkout_csp.contains("https://*.toss.im"));

    // 2. Fail redirect keeps room PENDING_PAYMENT and does not reflect untrusted query strings.
    let fail = server
        .json_req(
            "GET",
            &format!(
                "/r/{token_a}/checkout/fail?code=USER_CANCEL&message=%3Cscript%3Eevil%3C/script%3E"
            ),
            None,
        )
        .await;
    assert_eq!(fail.status, 409);
    assert!(!fail.body.contains("<script>evil</script>"));
    let status_after_fail: String = sqlx::query_scalar("SELECT status FROM rooms WHERE id = $1")
        .bind(room_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status_after_fail, "PENDING_PAYMENT");

    // 3. Success redirect confirms with Toss mock and transitions room to CREATED.
    let pkey = "toss_pk_happy_1";
    let success = server
        .json_req(
            "GET",
            &format!(
                "/r/{token_a}/checkout/success?paymentKey={pkey}&orderId={room_id}&amount={PRICE}"
            ),
            None,
        )
        .await;
    assert_eq!(success.status, 303);
    assert_eq!(success.header("location").unwrap(), format!("/r/{token_a}"));
    {
        let st = mock_state.lock().unwrap();
        assert!(st.saw_auth);
        assert_eq!(st.confirm_calls, 1);
    }
    let (provider, pay_status): (String, String) =
        sqlx::query_as("SELECT provider, status FROM payments WHERE payment_key = $1")
            .bind(pkey)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(provider, "toss");
    assert_eq!(pay_status, "CONFIRMED");

    // 4. Already-processed confirm falls back to GET /v1/payments/{key} idempotently.
    let direct_confirm = gateway
        .confirm(ConfirmRequest {
            room_id: RoomId(room_id),
            payment_key: pkey.into(),
            amount_won: PRICE,
        })
        .await
        .unwrap();
    assert_eq!(direct_confirm.payment_key, pkey);
    assert_eq!(direct_confirm.amount_won, PRICE);

    // 5. Expire room while Toss /cancel returns 500 -> REFUND_FAILED, then retry -> REFUNDED.
    let store = RoomStore::new(
        pool.clone(),
        Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table())),
            Some(enclave.clone()),
        )),
    );
    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '8 days' WHERE id = $1")
        .bind(room_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    mock_state.lock().unwrap().fail_cancel_500 = true;
    let fast_policy = RefundPolicy {
        max_attempts: 2,
        base_backoff: Duration::from_millis(1),
    };
    let sweep1 = sweep_due(
        &pool,
        gateway.as_ref(),
        &fast_policy,
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!(sweep1.failed, 1);
    let failed_rows = list_payments(&pool, true).await.unwrap();
    assert_eq!(failed_rows.len(), 1);
    let pay_id = failed_rows[0].id;

    mock_state.lock().unwrap().fail_cancel_500 = false;
    let retried = retry_refund(&pool, gateway.as_ref(), pay_id, OffsetDateTime::now_utc())
        .await
        .unwrap();
    assert!(matches!(retried, RetryOutcome::Refunded { .. }));
    {
        let st = mock_state.lock().unwrap();
        let expected_idem = refund_idempotency_key(pay_id);
        assert!(st.cancel_keys.iter().all(|k| k == &expected_idem));
        assert!(st.cancel_amounts.iter().all(|&a| a == PRICE));
    }

    // 6. Webhook verifies via Toss GET: forged DONE status is ignored when Toss reports ABORTED.
    let created2 = server
        .json_req("POST", "/api/rooms", Some(&json!({"level": "VERIFIED"})))
        .await;
    assert_eq!(created2.status, 201);
    let room2_id: Uuid =
        sqlx::query_scalar("SELECT id FROM rooms ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let forged_key = "toss_pk_forged_1";
    mock_state.lock().unwrap().payments.insert(
        forged_key.into(),
        (room2_id.to_string(), PRICE, "ABORTED".into()),
    );
    let forged_body = json!({
        "eventType": "PAYMENT_STATUS_CHANGED",
        "createdAt": "2026-12-16T12:00:00+09:00",
        "data": { "paymentKey": forged_key, "status": "DONE" }
    });
    let wh1 = server
        .json_req("POST", "/api/pay/webhook", Some(&forged_body))
        .await;
    assert_eq!(wh1.status, 200);
    let r2_status: String = sqlx::query_scalar("SELECT status FROM rooms WHERE id = $1")
        .bind(room2_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(r2_status, "PENDING_PAYMENT");

    // 7. Replaying exact same Toss webhook returns duplicate without another Toss fetch.
    let fetches_before = mock_state.lock().unwrap().fetch_calls;
    let wh2 = server
        .json_req("POST", "/api/pay/webhook", Some(&forged_body))
        .await;
    assert_eq!(wh2.status, 200);
    assert!(wh2.body.contains("duplicate"));
    assert_eq!(mock_state.lock().unwrap().fetch_calls, fetches_before);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn tiered_refund_cancels_full_on_zero_completed_and_4000_on_single_partner_completed(
    pool: PgPool,
) {
    use verify::payments::toss::{TossGateway, TossSettings};

    let enclave = Arc::new(InProcessEnclave::new());
    let store = make_store(pool.clone(), Some(enclave.clone()));
    let (mock_base, mock_state) = spawn_mock_toss().await;
    let settings = TossSettings::parse(
        "test_gsk_docs_OaPz8L5KdmQXkzRz3y47BMw6",
        "test_gck_docs_Ovk5rk1EwkEbP0W43n07xlzm",
        Some(&mock_base),
    )
    .unwrap();
    let toss = TossGateway::new(&settings);

    // Case A: 0-person completed expiry (CREATED -> EXPIRED) refunds 100% (9,900원).
    let room_zero = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    mock_state.lock().unwrap().payments.insert(
        "pk-zero".into(),
        (room_zero.room_id.0.to_string(), PRICE, "DONE".into()),
    );
    confirm_payment(
        &pool,
        &toss,
        PRICE,
        ConfirmInput {
            room_id: room_zero.room_id,
            payment_key: "pk-zero".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '8 days' WHERE id = $1")
        .bind(room_zero.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    // Case B: 1-person completed expiry (WAITING_FOR_PARTNER -> EXPIRED) retains 5,900원 and refunds 4,000원,
    // while any duplicate payment on the same room still refunds 100% (9,900원).
    let room_one = store
        .create(&VerificationLevel::verified_all_checks())
        .await
        .unwrap();
    mock_state.lock().unwrap().payments.insert(
        "pk-one".into(),
        (room_one.room_id.0.to_string(), PRICE, "DONE".into()),
    );
    mock_state.lock().unwrap().payments.insert(
        "pk-one-dup".into(),
        (room_one.room_id.0.to_string(), PRICE, "DONE".into()),
    );
    confirm_payment(
        &pool,
        &toss,
        PRICE,
        ConfirmInput {
            room_id: room_one.room_id,
            payment_key: "pk-one".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap();

    let tok_a = enclave
        .mint_token(room_one.room_id, Partner::A, "steady")
        .await;
    let sub_a = store
        .submit(
            room_one.room_id,
            Partner::A,
            &room_one.token_a,
            &room_one.key,
            &Submission::verified(tok_a),
        )
        .await
        .unwrap();
    assert_eq!(sub_a.to, RoomStatus::WaitingForPartner);

    // Duplicate payment arriving while WAITING_FOR_PARTNER must refund full 9,900원 immediately.
    let dup_err = confirm_payment(
        &pool,
        &toss,
        PRICE,
        ConfirmInput {
            room_id: room_one.room_id,
            payment_key: "pk-one-dup".into(),
            amount_won: PRICE,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        dup_err,
        ConfirmError::DuplicateRefunded {
            status: PaymentStatus::Refunded,
            ..
        }
    ));

    // Expire room_one after Partner A verified but Partner B never joined -> partial refund 4,000원!
    sqlx::query("UPDATE rooms SET paid_at = paid_at - interval '8 days' WHERE id = $1")
        .bind(room_one.room_id.0)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        store.expire_due(OffsetDateTime::now_utc()).await.unwrap(),
        1
    );

    let sweep = sweep_due(
        &pool,
        &toss,
        &RefundPolicy::with_backoff(Duration::ZERO),
        OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert_eq!((sweep.refunded, sweep.failed), (2, 0));

    {
        let st = mock_state.lock().unwrap();
        // Order of cancels:
        // 1. pk-one-dup immediate duplicate refund -> 9,900
        // 2. pk-zero (0-person expiry) -> 9,900 (CANCELED)
        // 3. pk-one (1-person expiry) -> 4,000 (PARTIAL_CANCELED)
        assert_eq!(st.cancel_amounts, vec![9_900, 9_900, 4_000]);
        assert_eq!(st.payments["pk-zero"].2, "CANCELED");
        assert_eq!(st.payments["pk-one"].2, "PARTIAL_CANCELED");
    }

    // Verify payments table accurately records refunded_amount_won (9,900 vs 4,000) for accounting.
    let all_rows = list_payments(&pool, false).await.unwrap();
    let zero_row = all_rows
        .iter()
        .find(|r| r.room_id == room_zero.room_id)
        .unwrap();
    assert_eq!(zero_row.refunded_amount_won, Some(9_900));
    let mut one_refunded: Vec<Option<i64>> = all_rows
        .iter()
        .filter(|r| r.room_id == room_one.room_id)
        .map(|r| r.refunded_amount_won)
        .collect();
    one_refunded.sort();
    assert_eq!(one_refunded, vec![Some(4_000), Some(9_900)]);
}
