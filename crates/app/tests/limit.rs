use std::collections::BTreeSet;
use std::io::Write;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use enclave::{
    BoxFuture, CheckKind, CombineOutput, EnclaveKeys, PinnedKey, ReportToken, SessionId,
    SessionSpec, UnixSeconds,
};
use engine::PercentileTable;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use verify::config::{AppEnv, ConfigError, DEFAULT_ENCLAVE_DAILY_CAP, parse_trusted_proxies};
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::http::AppServices;
use verify::http::funnel::TrustedProxies;
use verify::http::limit::RateLimiter;
use verify::payments::fake::FakeGateway;
use verify::payments::gateway::PaymentGateway;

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

fn table() -> PercentileTable {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/mdis/synthetic-table.json");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(&text).unwrap()
}

struct TestClock(Arc<Mutex<Instant>>);

impl TestClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn clock(&self) -> verify::http::limit::Clock {
        let shared = self.0.clone();
        Arc::new(move || *shared.lock().unwrap())
    }

    fn advance(&self, delta: Duration) {
        let mut guard = self.0.lock().unwrap();
        *guard += delta;
    }
}

struct StubEnclave {
    pinned: PinnedKey,
    sessions_opened: AtomicUsize,
}

impl StubEnclave {
    fn new() -> Self {
        let keys = EnclaveKeys::ephemeral();
        let pinned = PinnedKey::from_verifying_key(keys.verifying_key());
        Self {
            pinned,
            sessions_opened: AtomicUsize::new(0),
        }
    }

    fn sessions_opened(&self) -> usize {
        self.sessions_opened.load(Ordering::SeqCst)
    }
}

impl EnclaveClient for StubEnclave {
    fn verifying_key(&self) -> &PinnedKey {
        &self.pinned
    }

    fn create_session<'a>(
        &'a self,
        _spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async move {
            self.sessions_opened.fetch_add(1, Ordering::SeqCst);
            Ok(OpenedSession {
                session_id: SessionId::generate(),
                expires_at: UnixSeconds(UnixSeconds::now().0 + 600),
            })
        })
    }

    fn create_web_session<'a>(
        &'a self,
        _spec: &'a SessionSpec,
        _return_url: &'a str,
        _approvals_per_person: u8,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async move {
            self.sessions_opened.fetch_add(1, Ordering::SeqCst);
            Ok(OpenedSession {
                session_id: SessionId::generate(),
                expires_at: UnixSeconds(UnixSeconds::now().0 + 600),
            })
        })
    }

    fn combine<'a>(
        &'a self,
        _input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<CombineOutput, EnclaveError>> {
        Box::pin(async move {
            Err(EnclaveError::Rejected {
                status: 503,
                code: "unused".into(),
            })
        })
    }

    fn refresh<'a>(
        &'a self,
        _report_token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>> {
        Box::pin(async move {
            Err(EnclaveError::Rejected {
                status: 503,
                code: "unused".into(),
            })
        })
    }
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

struct Server {
    addr: SocketAddr,
}

impl Server {
    async fn start(
        pool: PgPool,
        trusted_proxies: TrustedProxies,
        public_origin: Option<String>,
        enclave: Option<Arc<dyn EnclaveClient>>,
        rate_limiter: Arc<RateLimiter>,
    ) -> Self {
        capture_logs();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let gateway: Arc<dyn PaymentGateway> =
            Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
        let app = verify::http::app_with_options(
            pool,
            table(),
            AppServices {
                enclave,
                enclave_origin: Some("http://127.0.0.1:4999".into()),
                public_origin,
                verified_checks: CheckKind::ALL.into_iter().collect::<BTreeSet<_>>(),
                gateway,
                verified_price_won: 9_900,
                approvals_per_person: 2,
                trusted_proxies,
                enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
                result_retention_days: verify::config::DEFAULT_RESULT_RETENTION_DAYS,
                rate_limiter: Some(rate_limiter),
            },
        )
        .into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { addr }
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        extra_headers: &str,
    ) -> Reply {
        let payload = body.map(|b| serde_json::to_vec(b).unwrap());
        self.send_bytes(
            method,
            path,
            payload.as_deref(),
            payload.as_ref().map(|_| "application/json"),
            extra_headers,
        )
        .await
    }

    async fn send_form(&self, path: &str, form_body: &str, extra_headers: &str) -> Reply {
        self.send_bytes(
            "POST",
            path,
            Some(form_body.as_bytes()),
            Some("application/x-www-form-urlencoded"),
            extra_headers,
        )
        .await
    }

    async fn send_bytes(
        &self,
        method: &str,
        path: &str,
        payload: Option<&[u8]>,
        content_type: Option<&str>,
        extra_headers: &str,
    ) -> Reply {
        let mut stream = TcpStream::connect(self.addr).await.unwrap();
        let mut raw = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n{extra_headers}",
            self.addr.port()
        );
        if let (Some(bytes), Some(ct)) = (payload, content_type) {
            raw.push_str(&format!(
                "Content-Type: {ct}\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        raw.push_str("\r\n");
        stream.write_all(raw.as_bytes()).await.unwrap();
        if let Some(bytes) = payload {
            stream.write_all(bytes).await.unwrap();
        }
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap();
        Reply {
            status,
            head: head.to_owned(),
            body: body.to_owned(),
        }
    }
}

async fn create_paid_verified_room(server: &Server, xff: &str) -> (String, String) {
    let created = server
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "VERIFIED" })),
            &format!("X-Forwarded-For: {xff}\r\n"),
        )
        .await;
    assert_eq!(created.status, 201, "create failed: {}", created.body);
    let room = created.json();
    let room_id = room["room_id"].as_str().unwrap().to_owned();
    let tok_a = room["token_a"].as_str().unwrap().to_owned();
    let paid = server
        .send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({
                "room_id": room_id,
                "payment_key": format!("fake-{room_id}"),
                "amount_won": 9_900,
            })),
            "",
        )
        .await;
    assert_eq!(paid.status, 200, "pay confirm failed: {}", paid.body);
    (room_id, tok_a)
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn room_create_limit_is_10_per_hour_per_ip_with_retry_after_and_window_reset(pool: PgPool) {
    let clock = TestClock::new();
    let limiter = Arc::new(RateLimiter::with_clock(
        DEFAULT_ENCLAVE_DAILY_CAP,
        clock.clock(),
    ));
    let server = Server::start(
        pool,
        TrustedProxies::parse("127.0.0.1/32").unwrap(),
        None,
        None,
        limiter,
    )
    .await;

    for i in 0..10 {
        let reply = server
            .send(
                "POST",
                "/api/rooms",
                None,
                "X-Forwarded-For: 198.51.100.10\r\n",
            )
            .await;
        assert_eq!(reply.status, 201, "request {i} should succeed");
    }

    let blocked = server
        .send(
            "POST",
            "/api/rooms",
            None,
            "X-Forwarded-For: 198.51.100.10\r\n",
        )
        .await;
    assert_eq!(blocked.status, 429);
    let retry_after: u64 = blocked
        .header("retry-after")
        .expect("Retry-After header")
        .parse()
        .unwrap();
    assert!(
        (1..=3600).contains(&retry_after),
        "retry_after={retry_after}"
    );
    let body = blocked.json();
    assert_eq!(body["error"], "rate_limited");
    assert_eq!(body["limit_url"], "/limited?kind=room");

    let other_ip = server
        .send(
            "POST",
            "/api/rooms",
            None,
            "X-Forwarded-For: 203.0.113.20\r\n",
        )
        .await;
    assert_eq!(other_ip.status, 201, "another IP keeps its own bucket");

    clock.advance(Duration::from_secs(3600));
    let after_window = server
        .send(
            "POST",
            "/api/rooms",
            None,
            "X-Forwarded-For: 198.51.100.10\r\n",
        )
        .await;
    assert_eq!(after_window.status, 201, "window expired");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn forged_forwarded_header_uses_peer_bucket_when_trusted_proxies_empty(pool: PgPool) {
    let clock = TestClock::new();
    let limiter = Arc::new(RateLimiter::with_clock(
        DEFAULT_ENCLAVE_DAILY_CAP,
        clock.clock(),
    ));
    let server = Server::start(pool, TrustedProxies::empty(), None, None, limiter).await;

    for i in 1..=10 {
        let reply = server
            .send(
                "POST",
                "/api/rooms",
                None,
                &format!("X-Forwarded-For: 198.51.100.{i}\r\n"),
            )
            .await;
        assert_eq!(reply.status, 201);
    }

    let blocked = server
        .send(
            "POST",
            "/api/rooms",
            None,
            "X-Forwarded-For: 203.0.113.99\r\n",
        )
        .await;
    assert_eq!(
        blocked.status, 429,
        "forged header must not bypass peer bucket"
    );
    assert!(blocked.header("retry-after").is_some());
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn enclave_session_limit_is_30_per_day_per_ip_and_31st_opens_no_session(pool: PgPool) {
    let clock = TestClock::new();
    let limiter = Arc::new(RateLimiter::with_clock(100, clock.clock()));
    let enclave = Arc::new(StubEnclave::new());
    let server = Server::start(
        pool,
        TrustedProxies::parse("127.0.0.1/32").unwrap(),
        None,
        Some(enclave.clone()),
        limiter,
    )
    .await;

    let mut tokens = Vec::new();
    for i in 1..=11 {
        let (_, tok_a) = create_paid_verified_room(&server, &format!("198.51.100.{i}")).await;
        tokens.push(tok_a);
    }

    let ip_header = "X-Forwarded-For: 203.0.113.55\r\n";
    for tok in &tokens[..10] {
        for attempt in 0..3 {
            let reply = server
                .send(
                    "POST",
                    &format!("/api/r/{tok}/auth/start"),
                    Some(&json!({ "consented": true })),
                    ip_header,
                )
                .await;
            assert_eq!(
                reply.status, 200,
                "room {tok} attempt {attempt} failed: {}",
                reply.body
            );
        }
    }
    assert_eq!(enclave.sessions_opened(), 30);

    let tok_11 = &tokens[10];
    let consent_page = server
        .send("GET", &format!("/r/{tok_11}/consent"), None, ip_header)
        .await;
    assert_eq!(consent_page.status, 429);
    assert!(consent_page.header("retry-after").is_some());
    assert!(consent_page.body.contains("data-page=\"limited\""));
    assert!(consent_page.body.contains("data-limit-kind=\"session\""));

    let blocked = server
        .send(
            "POST",
            &format!("/api/r/{tok_11}/auth/start"),
            Some(&json!({ "consented": true })),
            ip_header,
        )
        .await;
    assert_eq!(blocked.status, 429);
    assert!(blocked.header("retry-after").is_some());
    let body = blocked.json();
    assert_eq!(body["error"], "rate_limited");
    assert_eq!(body["limit_url"], "/limited?kind=session");
    assert_eq!(
        enclave.sessions_opened(),
        30,
        "31st attempt must open no enclave session"
    );

    let other_ip = server
        .send(
            "POST",
            &format!("/api/r/{tok_11}/auth/start"),
            Some(&json!({ "consented": true })),
            "X-Forwarded-For: 203.0.113.77\r\n",
        )
        .await;
    assert_eq!(other_ip.status, 200);
    assert_eq!(enclave.sessions_opened(), 31);

    clock.advance(Duration::from_secs(24 * 60 * 60));
    let after_day = server
        .send(
            "POST",
            &format!("/api/r/{tok_11}/auth/start"),
            Some(&json!({ "consented": true })),
            ip_header,
        )
        .await;
    assert_eq!(after_day.status, 200);
    assert_eq!(enclave.sessions_opened(), 32);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn daily_enclave_cap_blocks_second_verified_room_while_free_room_works(pool: PgPool) {
    let clock = TestClock::new();
    let limiter = Arc::new(RateLimiter::with_clock(1, clock.clock()));
    let enclave = Arc::new(StubEnclave::new());
    let server = Server::start(
        pool,
        TrustedProxies::parse("127.0.0.1/32").unwrap(),
        None,
        Some(enclave.clone()),
        limiter,
    )
    .await;

    let start_before = server.send("GET", "/", None, "").await;
    assert_eq!(start_before.status, 200);
    assert!(start_before.body.contains("오늘 접수 가능 1 / 1건"));
    assert!(!start_before.body.contains("오늘은 접수가 끝났어요"));

    let (_, tok_a) = create_paid_verified_room(&server, "198.51.100.1").await;
    let first_auth = server
        .send(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true })),
            "X-Forwarded-For: 198.51.100.1\r\n",
        )
        .await;
    assert_eq!(first_auth.status, 200);
    assert_eq!(enclave.sessions_opened(), 1);

    let start_capped = server.send("GET", "/", None, "").await;
    assert_eq!(start_capped.status, 200);
    assert!(start_capped.body.contains("오늘은 접수가 끝났어요"));
    assert!(start_capped.body.contains("무료 계산 시작"));

    let second_verified = server
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "VERIFIED" })),
            "X-Forwarded-For: 198.51.100.2\r\n",
        )
        .await;
    assert_eq!(second_verified.status, 429);
    assert!(second_verified.header("retry-after").is_some());
    let second_json = second_verified.json();
    assert_eq!(second_json["error"], "daily_cap_reached");
    assert_eq!(second_json["limit_url"], "/limited?kind=cap");

    let second_auth = server
        .send(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true })),
            "X-Forwarded-For: 198.51.100.2\r\n",
        )
        .await;
    assert_eq!(second_auth.status, 429);
    assert_eq!(enclave.sessions_opened(), 1);

    let free_room = server
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            "X-Forwarded-For: 198.51.100.2\r\n",
        )
        .await;
    assert_eq!(free_room.status, 201, "free rooms must keep working");

    for kind in ["room", "session", "cap"] {
        let page = server
            .send("GET", &format!("/limited?kind={kind}"), None, "")
            .await;
        assert_eq!(page.status, 429);
        assert!(page.body.contains("data-page=\"limited\""));
        for forbidden in ["검증", "자산 확인", "탈락", "연체", "카드론", "현금서비스"]
        {
            assert!(
                !page.body.contains(forbidden),
                "limited?kind={kind} contains forbidden word {forbidden}"
            );
        }
        if kind == "cap" {
            assert!(page.body.contains("오늘은 접수가 끝났어요"));
        }
    }

    clock.advance(Duration::from_secs(24 * 60 * 60));
    let start_next_day = server.send("GET", "/", None, "").await;
    assert!(start_next_day.body.contains("오늘 접수 가능 1 / 1건"));
    let next_day_verified = server
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "VERIFIED" })),
            "X-Forwarded-For: 198.51.100.3\r\n",
        )
        .await;
    assert_eq!(next_day_verified.status, 201);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn security_headers_present_on_every_page_and_hsts_only_on_https(pool: PgPool) {
    let https_server = Server::start(
        pool.clone(),
        TrustedProxies::empty(),
        Some("https://verify.co".into()),
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let http_server = Server::start(
        pool,
        TrustedProxies::empty(),
        Some("http://127.0.0.1:3000".into()),
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;

    let room = https_server
        .send("POST", "/api/rooms", None, "")
        .await
        .json();
    let tok_a = room["token_a"].as_str().unwrap();
    let report_path = format!("/r/{tok_a}/report");

    for (method, path) in [
        ("HEAD", "/"),
        ("GET", "/"),
        ("HEAD", report_path.as_str()),
        ("GET", report_path.as_str()),
        ("GET", "/limited?kind=cap"),
        ("GET", "/does-not-exist"),
    ] {
        let reply = https_server.send(method, path, None, "").await;
        assert_eq!(
            reply.header("strict-transport-security"),
            Some("max-age=31536000; includeSubDomains"),
            "{method} {path}"
        );
        assert_eq!(
            reply.header("referrer-policy"),
            Some("no-referrer"),
            "{method} {path}"
        );
        assert_eq!(
            reply.header("x-content-type-options"),
            Some("nosniff"),
            "{method} {path}"
        );
        let csp = reply.header("content-security-policy").expect("CSP header");
        assert!(
            csp.contains("frame-ancestors 'none'"),
            "{method} {path}: {csp}"
        );
    }

    for (method, path) in [("HEAD", "/"), ("GET", "/limited")] {
        let reply = http_server.send(method, path, None, "").await;
        assert_eq!(
            reply.header("strict-transport-security"),
            None,
            "http origin must not send HSTS on {method} {path}"
        );
        assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(reply.header("x-content-type-options"), Some("nosniff"));
        assert!(
            reply
                .header("content-security-policy")
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn health_is_never_rate_limited(pool: PgPool) {
    let server = Server::start(
        pool,
        TrustedProxies::empty(),
        None,
        None,
        Arc::new(RateLimiter::new(0)),
    )
    .await;

    for i in 0..1000 {
        let reply = server.send("GET", "/api/health", None, "").await;
        assert_eq!(
            reply.status, 200,
            "health call {i} returned {}",
            reply.status
        );
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn limit_hit_log_contains_route_and_no_ip_address(pool: PgPool) {
    let server = Server::start(
        pool,
        TrustedProxies::parse("127.0.0.1/32").unwrap(),
        None,
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;

    let marker_ip = "198.51.100.242";
    for _ in 0..10 {
        let reply = server
            .send(
                "POST",
                "/api/rooms",
                None,
                &format!("X-Forwarded-For: {marker_ip}\r\n"),
            )
            .await;
        assert_eq!(reply.status, 201);
    }
    let blocked = server
        .send(
            "POST",
            "/api/rooms",
            None,
            &format!("X-Forwarded-For: {marker_ip}\r\n"),
        )
        .await;
    assert_eq!(blocked.status, 429);

    let captured = logs();
    let limit_lines: Vec<&str> = captured
        .lines()
        .filter(|line| line.contains("rate limited route=/api/rooms"))
        .collect();
    assert!(
        !limit_lines.is_empty(),
        "expected rate limited log line, got:\n{captured}"
    );
    for line in limit_lines {
        assert!(!line.contains(marker_ip), "IP leaked in log: {line}");
        assert!(!line.contains("127.0.0.1"), "peer IP leaked in log: {line}");
    }
}

#[test]
fn production_mode_refuses_fake_gateway_and_empty_trusted_proxies() {
    let bin = env!("CARGO_BIN_EXE_verify");

    let missing_origin = Command::new(bin)
        .args(["serve", "--port", "0"])
        .env_remove("ENCLAVE_ATTESTATION")
        .env_remove("PUBLIC_ORIGIN")
        .env_remove("TRUSTED_PROXIES")
        .env("VERIFY_ENV", "production")
        .env("DATABASE_URL", "postgres://localhost/verify")
        .output()
        .unwrap();
    assert!(
        !missing_origin.status.success(),
        "must refuse missing PUBLIC_ORIGIN in prod"
    );
    let stderr = String::from_utf8_lossy(&missing_origin.stderr);
    assert!(
        stderr.contains("PUBLIC_ORIGIN"),
        "stderr must name PUBLIC_ORIGIN, got: {stderr}"
    );

    let missing_proxies = Command::new(bin)
        .args(["serve", "--port", "0"])
        .env_remove("ENCLAVE_ATTESTATION")
        .env_remove("TRUSTED_PROXIES")
        .env("VERIFY_ENV", "production")
        .env("PUBLIC_ORIGIN", "https://verify.co")
        .env("DATABASE_URL", "postgres://localhost/verify")
        .output()
        .unwrap();
    assert!(
        !missing_proxies.status.success(),
        "must refuse empty TRUSTED_PROXIES in prod"
    );
    let stderr = String::from_utf8_lossy(&missing_proxies.stderr);
    assert!(
        stderr.contains("TRUSTED_PROXIES"),
        "stderr must name TRUSTED_PROXIES, got: {stderr}"
    );

    let output = Command::new(bin)
        .args(["serve", "--port", "0"])
        .env_remove("ENCLAVE_ATTESTATION")
        .env("VERIFY_ENV", "production")
        .env("PUBLIC_ORIGIN", "https://verify.co")
        .env("TRUSTED_PROXIES", "127.0.0.1/32")
        .env("PAYMENT_GATEWAY", "fake")
        .env("DATABASE_URL", "postgres://localhost/verify")
        .output()
        .unwrap();
    assert!(!output.status.success(), "must refuse fake gateway in prod");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("PAYMENT_GATEWAY"),
        "stderr must name PAYMENT_GATEWAY, got: {stderr}"
    );

    let err = parse_trusted_proxies(AppEnv::Production, None).unwrap_err();
    assert_eq!(err, ConfigError::Missing("TRUSTED_PROXIES"));
    assert!(err.to_string().contains("TRUSTED_PROXIES"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn vc_client_cookie_sets_secure_only_on_https_public_origin(pool: PgPool) {
    let https = Server::start(
        pool.clone(),
        TrustedProxies::empty(),
        Some("https://verify.co".into()),
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let https_reply = https.send("GET", "/", None, "").await;
    let https_cookie = https_reply.header("set-cookie").unwrap();
    assert!(https_cookie.contains("; Secure"), "{https_cookie}");

    let http = Server::start(
        pool,
        TrustedProxies::empty(),
        Some("http://127.0.0.1:3000".into()),
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let http_reply = http.send("GET", "/", None, "").await;
    let http_cookie = http_reply.header("set-cookie").unwrap();
    assert!(!http_cookie.contains("; Secure"), "{http_cookie}");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn origin_guard_rejects_cross_site_posts_and_allows_same_origin_absent_and_webhook(
    pool: PgPool,
) {
    let prod_like = Server::start(
        pool.clone(),
        TrustedProxies::empty(),
        Some("https://verify.co".into()),
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;

    let evil = prod_like
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            "Origin: https://evil.example\r\n",
        )
        .await;
    assert_eq!(
        (evil.status, evil.json()),
        (403, json!({ "error": "forbidden_origin" }))
    );

    let same = prod_like
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            "Origin: https://verify.co\r\n",
        )
        .await;
    assert_eq!(same.status, 201);

    let absent = prod_like
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            "",
        )
        .await;
    assert_eq!(absent.status, 201);

    let webhook = prod_like
        .send(
            "POST",
            "/api/pay/webhook",
            Some(&json!({ "event_id": "e", "payment_key": "p" })),
            "Origin: https://evil.example\r\n",
        )
        .await;
    assert_eq!(webhook.status, 401);

    let dev = Server::start(
        pool,
        TrustedProxies::empty(),
        None,
        None,
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let dev_cross_port = dev
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            "Origin: http://127.0.0.1:9999\r\n",
        )
        .await;
    assert_eq!(dev_cross_port.status, 403);
    let dev_same = dev
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "SELF_TYPED" })),
            &format!("Origin: http://127.0.0.1:{}\r\n", dev.addr.port()),
        )
        .await;
    assert_eq!(dev_same.status, 201);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn origin_guard_allows_null_origin_only_with_same_origin_sec_fetch_site(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let dev = Server::start(
        pool.clone(),
        TrustedProxies::empty(),
        None,
        Some(enclave.clone()),
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let created_dev = dev
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "VERIFIED" })),
            "",
        )
        .await;
    assert_eq!(created_dev.status, 201);
    let room_dev = created_dev.json();
    let room_id_dev = room_dev["room_id"].as_str().unwrap();
    let tok_a_dev = room_dev["token_a"].as_str().unwrap();
    let form_dev = format!(
        "room_id={room_id_dev}&payment_key=fake-{room_id_dev}&amount_won=9900&token={tok_a_dev}"
    );

    for extra_headers in [
        "Origin: null\r\n",
        "Origin: null\r\nSec-Fetch-Site: cross-site\r\n",
        "Origin: null\r\nSec-Fetch-Site: same-site\r\n",
        "Origin: null\r\nSec-Fetch-Site: none\r\n",
        "Origin: null\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Site: cross-site\r\n",
        "Origin: https://evil.example\r\nSec-Fetch-Site: same-origin\r\n",
    ] {
        let rejected = dev
            .send_form("/api/pay/confirm", &form_dev, extra_headers)
            .await;
        assert_eq!(
            rejected.status, 403,
            "headers should be rejected: {extra_headers} (body: {})",
            rejected.body
        );
        assert_eq!(rejected.json(), json!({ "error": "forbidden_origin" }));
    }

    let allowed_dev = dev
        .send_form(
            "/api/pay/confirm",
            &form_dev,
            "Origin: null\r\nSec-Fetch-Site: same-origin\r\n",
        )
        .await;
    assert_eq!(allowed_dev.status, 303, "body: {}", allowed_dev.body);
    assert_eq!(
        allowed_dev.header("location"),
        Some(format!("/r/{tok_a_dev}").as_str())
    );

    let duplicate_origin = dev
        .send_form(
            "/api/pay/confirm",
            &form_dev,
            &format!(
                "Origin: http://127.0.0.1:{}\r\nOrigin: https://evil.example\r\n",
                dev.addr.port()
            ),
        )
        .await;
    assert_eq!(duplicate_origin.status, 403);
    assert_eq!(
        duplicate_origin.json(),
        json!({ "error": "forbidden_origin" })
    );

    let prod_like = Server::start(
        pool,
        TrustedProxies::empty(),
        Some("https://verify.co".into()),
        Some(enclave),
        Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
    )
    .await;
    let created_prod = prod_like
        .send(
            "POST",
            "/api/rooms",
            Some(&json!({ "level": "VERIFIED" })),
            "Origin: https://verify.co\r\n",
        )
        .await;
    assert_eq!(created_prod.status, 201);
    let room_prod = created_prod.json();
    let room_id_prod = room_prod["room_id"].as_str().unwrap();
    let tok_a_prod = room_prod["token_a"].as_str().unwrap();
    let form_prod = format!(
        "room_id={room_id_prod}&payment_key=fake-{room_id_prod}&amount_won=9900&token={tok_a_prod}"
    );

    for extra_headers in [
        "Origin: null\r\n",
        "Origin: null\r\nSec-Fetch-Site: cross-site\r\n",
        "Origin: https://evil.example\r\nSec-Fetch-Site: same-origin\r\n",
    ] {
        let rejected = prod_like
            .send_form("/api/pay/confirm", &form_prod, extra_headers)
            .await;
        assert_eq!(
            rejected.status, 403,
            "prod headers should be rejected: {extra_headers} (body: {})",
            rejected.body
        );
        assert_eq!(rejected.json(), json!({ "error": "forbidden_origin" }));
    }

    let allowed_prod = prod_like
        .send_form(
            "/api/pay/confirm",
            &form_prod,
            "Origin: null\r\nSec-Fetch-Site: same-origin\r\n",
        )
        .await;
    assert_eq!(allowed_prod.status, 303, "body: {}", allowed_prod.body);
    assert_eq!(
        allowed_prod.header("location"),
        Some(format!("/r/{tok_a_prod}").as_str())
    );
}

struct FailingEnclave {
    pinned: PinnedKey,
}

impl FailingEnclave {
    fn new() -> Self {
        let keys = EnclaveKeys::ephemeral();
        Self {
            pinned: PinnedKey::from_verifying_key(keys.verifying_key()),
        }
    }
}

impl EnclaveClient for FailingEnclave {
    fn verifying_key(&self) -> &PinnedKey {
        &self.pinned
    }

    fn create_session<'a>(
        &'a self,
        _spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async { Err(EnclaveError::Transport) })
    }

    fn combine<'a>(
        &'a self,
        _input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<CombineOutput, EnclaveError>> {
        Box::pin(async { Err(EnclaveError::Transport) })
    }

    fn refresh<'a>(
        &'a self,
        _report_token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>> {
        Box::pin(async { Err(EnclaveError::Transport) })
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn concurrent_auth_start_caps_attempts_and_rollback_preserves_daily_cap(pool: PgPool) {
    let limiter = Arc::new(RateLimiter::new(5));
    let failing = Arc::new(FailingEnclave::new());
    let fail_server = Server::start(
        pool.clone(),
        TrustedProxies::empty(),
        None,
        Some(failing),
        limiter.clone(),
    )
    .await;
    let (_, tok_fail) = create_paid_verified_room(&fail_server, "198.51.100.1").await;
    let err_502 = fail_server
        .send(
            "POST",
            &format!("/api/r/{tok_fail}/auth/start"),
            Some(&json!({ "consented": true })),
            "",
        )
        .await;
    assert_eq!(err_502.status, 502);
    assert_eq!(limiter.daily_cap_status().remaining, 5);
    let recorded_after_fail: i64 =
        sqlx::query_scalar("SELECT count(*) FROM room_events WHERE event = 'AUTH_STARTED'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(recorded_after_fail, 0);

    let ok_enclave = Arc::new(StubEnclave::new());
    let ok_server = Arc::new(
        Server::start(
            pool.clone(),
            TrustedProxies::empty(),
            None,
            Some(ok_enclave.clone()),
            limiter.clone(),
        )
        .await,
    );
    let (_, tok_ok) = create_paid_verified_room(&ok_server, "198.51.100.2").await;
    let path = format!("/api/r/{tok_ok}/auth/start");
    let mut handles = Vec::new();
    for _ in 0..6 {
        let srv = ok_server.clone();
        let p = path.clone();
        handles.push(tokio::spawn(async move {
            srv.send("POST", &p, Some(&json!({ "consented": true })), "")
                .await
        }));
    }
    let mut ok_count = 0usize;
    let mut limited_count = 0usize;
    for h in handles {
        let reply = h.await.unwrap();
        match reply.status {
            200 => ok_count += 1,
            429 => {
                assert_eq!(reply.json()["error"], "auth_limit_reached");
                limited_count += 1;
            }
            other => panic!("unexpected status {other}: {}", reply.body),
        }
    }
    assert_eq!((ok_count, limited_count), (3, 3));
    assert_eq!(ok_enclave.sessions_opened(), 3);
    assert_eq!(limiter.daily_cap_status().remaining, 2);
}
