//! The room pages over real Postgres. Needs DATABASE_URL.

use std::collections::BTreeSet;
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use enclave::{
    BoxFuture, CheckKind, CombineOutput, EnclaveKeys, KeyRing, PartnerHeader, PartnerToken,
    PinnedKey, ReportToken, SessionId, SessionSpec, TOKEN_VERSION, UnixSeconds, VerifiedLevel,
    combine, refresh,
};
use engine::PercentileTable;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;
use verify::config::DEFAULT_ENCLAVE_DAILY_CAP;
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::http::AppServices;
use verify::http::funnel::TrustedProxies;
use verify::payments::fake::FakeGateway;
use verify::payments::gateway::PaymentGateway;
use verify::rooms::{AuthFailReason, EngineCompute, Partner, RoomId, RoomStore};

/// Every log line any test in this binary writes, at every level.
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
            .with_max_level(tracing::Level::TRACE)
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
    table_at("fixtures/mdis/synthetic-table.json")
}

fn table_at(relative: &str) -> PercentileTable {
    let text = std::fs::read_to_string(repo_path(relative)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// One partner's half of fixtures/engine/couple-a.json.
fn input(partner: &str) -> Value {
    let couple: Value =
        serde_json::from_slice(&std::fs::read(repo_path("fixtures/engine/couple-a.json")).unwrap())
            .unwrap();
    couple[partner].clone()
}

struct Server {
    addr: std::net::SocketAddr,
    pool: PgPool,
}

async fn serve_on(pool: PgPool, table: PercentileTable) -> Server {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = verify::http::app(pool.clone(), table);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Server { addr, pool }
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

    fn page(&self) -> &str {
        let at = self.body.find("data-page=\"").expect("an HTML page") + 11;
        let rest = &self.body[at..];
        &rest[..rest.find('"').unwrap()]
    }
}

impl Server {
    async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        self.send_with(method, path, body, "").await
    }

    /// `headers` is extra header lines, each ending in CRLF.
    async fn send_with(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        headers: &str,
    ) -> Reply {
        self.send_with_host(method, path, body, "x", headers).await
    }

    async fn send_with_host(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        host: &str,
        headers: &str,
    ) -> Reply {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut stream = TcpStream::connect(self.addr).await.unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\n\r\n{body}",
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

    async fn get(&self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }

    async fn submit(&self, token: &str, key: &str, input: Value) -> Reply {
        let body = json!({ "key": key, "level": "SELF_TYPED", "input": input });
        self.send("POST", &format!("/api/r/{token}/submit"), Some(&body))
            .await
    }

    async fn create(&self) -> Room {
        let reply = self.send("POST", "/api/rooms", None).await;
        assert_eq!(reply.status, 201);
        let v = reply.json();
        let room = Room {
            a: v["token_a"].as_str().unwrap().to_owned(),
            b: v["token_b"].as_str().unwrap().to_owned(),
            key: v["key"].as_str().unwrap().to_owned(),
            id: Uuid::nil(),
        };
        let id = room_id(&self.pool, &room.a).await;
        Room { id, ..room }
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

struct Room {
    a: String,
    b: String,
    key: String,
    id: Uuid,
}

async fn room_id(pool: &PgPool, token: &str) -> Uuid {
    let token = verify::rooms::ParticipantToken::parse(token).unwrap();
    sqlx::query_scalar("SELECT room_id FROM participants WHERE token_hash = $1")
        .bind(token.hash().as_bytes())
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn sealed_rows(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sealed_inputs WHERE room_id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Every row this room owns in every table, as Postgres prints it. bytea prints as hex.
async fn stored_rows(pool: &PgPool, id: Uuid) -> String {
    let mut all = String::new();
    for query in [
        "SELECT r::text FROM rooms r WHERE id = $1",
        "SELECT p::text FROM participants p WHERE room_id = $1",
        "SELECT s::text FROM sealed_inputs s WHERE room_id = $1",
        "SELECT e::text FROM room_events e WHERE room_id = $1",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query)
            .bind(id)
            .fetch_all(pool)
            .await
            .unwrap();
        all.push_str(&rows.join("\n"));
        all.push('\n');
    }
    all
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn pages_and_assets_answer(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let start = s.get("/").await;
    assert_eq!(start.status, 200);
    assert_eq!(start.page(), "start");
    assert_eq!(start.header("cache-control"), Some("no-store"));
    assert!(
        start
            .header("content-security-policy")
            .unwrap()
            .contains("script-src 'self'")
    );
    assert_eq!(start.header("referrer-policy"), Some("no-referrer"));
    for (path, kind) in [
        ("/static/room.js", "text/javascript; charset=utf-8"),
        ("/static/room.css", "text/css; charset=utf-8"),
        ("/static/PretendardVariable.woff2", "font/woff2"),
    ] {
        let reply = s.get(path).await;
        assert_eq!(reply.status, 200, "{path}");
        assert_eq!(reply.header("content-type"), Some(kind), "{path}");
    }
    let versioned_js = format!("/static/room.js?v={}", verify::http::room::ROOM_JS_HASH);
    let reply = s.get(&versioned_js).await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.header("cache-control"),
        Some("public, max-age=31536000, immutable")
    );
    assert!(reply.header("etag").is_some());
    for path in [
        "/nope",
        "/r/zz",
        &format!("/r/{}", "0".repeat(64)),
        "/r/ZZ/report",
    ] {
        let reply = s.get(path).await;
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.page(), "missing", "{path}");
    }
    let unknown = s.submit(&"0".repeat(64), &"0".repeat(64), input("a")).await;
    assert_eq!(
        (unknown.status, unknown.json()),
        (404, json!({ "error": "not_found" }))
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_room_runs_from_start_to_report(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    let (a, b, key) = (&room.a, &room.b, &room.key);

    assert_eq!(s.get(&format!("/r/{a}")).await.page(), "input");
    let join = s.get(&format!("/r/{b}")).await;
    assert_eq!((join.status, join.page()), (200, "join"));
    assert!(join.body.contains("방을 만들었어요"));
    assert!(join.body.contains("숫자 직접 입력"));
    assert_eq!(s.get(&format!("/r/{b}/input")).await.page(), "input");
    assert_eq!(s.get(&format!("/r/{a}/invite")).await.page(), "invite");
    assert_eq!(s.get(&format!("/r/{b}/invite")).await.status, 404);
    let early = s.get(&format!("/r/{a}/report")).await;
    assert_eq!((early.status, early.page()), (200, "waiting"));
    assert!(early.body.contains("7일 동안"));
    let status = s.get(&format!("/api/r/{a}/status")).await;
    assert_eq!(status.json(), json!({ "status": "WAITING" }));

    // Refused submits store nothing.
    let no_key = s
        .send(
            "POST",
            &format!("/api/r/{a}/submit"),
            Some(&json!({ "input": input("a") })),
        )
        .await;
    assert_eq!(
        (no_key.status, no_key.json()),
        (400, json!({ "error": "invalid_input" }))
    );
    let wrong_key = s.submit(a, &"ab".repeat(32), input("a")).await;
    assert_eq!(
        (wrong_key.status, wrong_key.json()),
        (403, json!({ "error": "wrong_key" }))
    );
    let mut empty = input("a");
    empty.as_object_mut().unwrap().remove("net_assets");
    let empty = s.submit(a, key, empty).await;
    assert_eq!(
        (empty.status, empty.json()),
        (400, json!({ "error": "invalid_input" }))
    );
    let other_level = s
        .send(
            "POST",
            &format!("/api/r/{a}/submit"),
            Some(&json!({ "key": key, "level": "VERIFIED", "input": input("a") })),
        )
        .await;
    assert_eq!(other_level.status, 409);
    assert_eq!(sealed_rows(&s.pool, room.id).await, 0);

    // A submits and sees their own percentile in the response, once.
    let private_a = s.submit(a, key, input("a")).await;
    assert_eq!((private_a.status, private_a.page()), (200, "private"));
    assert_eq!(private_a.header("cache-control"), Some("no-store"));
    assert!(private_a.body.contains("30~34세 여성 1인 가구"));
    assert!(
        private_a
            .body
            .contains(r#"<span class="big-num">16</span>"#)
    );
    assert!(private_a.body.contains(&format!("/r/{a}/invite")));
    assert_eq!(sealed_rows(&s.pool, room.id).await, 1);
    let again = s.submit(a, key, input("a")).await;
    assert_eq!(
        (again.status, again.json()),
        (409, json!({ "error": "already_submitted" }))
    );
    let back = s.get(&format!("/r/{a}")).await;
    assert_eq!(back.page(), "waiting");
    assert!(!back.body.contains("big-num"));
    let input_again = s.get(&format!("/r/{a}/input")).await;
    assert_eq!(input_again.status, 303);
    assert_eq!(
        input_again.header("location"),
        Some(format!("/r/{a}").as_str())
    );
    let join = s.get(&format!("/r/{b}")).await;
    assert!(join.body.contains("먼저 참여했어요"));

    // B submits, which opens the room.
    let private_b = s.submit(b, key, input("b")).await;
    assert_eq!((private_b.status, private_b.page()), (200, "private"));
    assert!(
        private_b
            .body
            .contains(r#"<span class="big-num">34</span>"#)
    );
    assert!(private_b.body.contains(&format!("/r/{b}/report")));
    assert_eq!(sealed_rows(&s.pool, room.id).await, 0);
    assert_eq!(
        s.get(&format!("/api/r/{a}/status")).await.json(),
        json!({ "status": "OPENED" })
    );
    let closed = s.submit(b, key, input("b")).await;
    assert_eq!(closed.status, 409);

    // Both see the same report, and it holds no single-person figure or input amount.
    let report_a = s.get(&format!("/r/{a}")).await;
    let report_b = s.get(&format!("/r/{b}/report")).await;
    assert_eq!((report_a.page(), report_b.page()), ("report", "report"));
    let strip = |body: &str| body.replace(a.as_str(), "").replace(b.as_str(), "");
    assert_eq!(strip(&report_a.body), strip(&report_b.body));
    let body = strip(&report_a.body);
    assert!(body.contains(r#"<span class="tier">STABLE</span>"#));
    assert!(body.contains("가구주 30~34세 부부 가구"));
    assert!(body.contains("출처 · SYNTHETIC test table"));
    assert!(!body.contains("출처 자세히"));
    for forbidden in [
        "1인 가구",
        "big-num",
        "상위 16%",
        "상위 34%",
        "18200",
        "18,200",
        "182000000",
        "9500",
        "9,500",
        "95000000",
        "3400000",
        "4100000",
        "1600000",
        "1900000",
        "340만",
        "410만",
        "160만",
        "190만",
    ] {
        assert!(!body.contains(forbidden), "the report shows {forbidden}");
    }
}

/// With the table built from published KOSIS figures, the private page names no sex or age and
/// shows a 5-point step, and the shared report names the householder age band, not 부부.
#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_published_table_words_both_pages_as_estimates(pool: PgPool) {
    let published = table_at("tables/kosis-2026.json");
    let expected_a: engine::PartnerInput = serde_json::from_value(input("a")).unwrap();
    let expected_a = engine::private_result(&expected_a, &published).unwrap();
    let s = serve_on(pool, published).await;
    let room = s.create().await;
    let (a, b, key) = (&room.a, &room.b, &room.key);

    let private_a = s.submit(a, key, input("a")).await;
    assert_eq!((private_a.status, private_a.page()), (200, "private"));
    assert!(private_a.body.contains("1인 가구 중 순자산"));
    assert!(private_a.body.contains("추정(공표통계 기반)"));
    assert!(private_a.body.contains("5% 단위"));
    assert_eq!(expected_a.top_percent % 5, 0);
    assert!(private_a.body.contains(&format!(
        r#"<span class="big-num">{}</span>"#,
        expected_a.top_percent
    )));
    for forbidden in ["여성", "남성", "30~34세", "부부"] {
        assert!(
            !private_a.body.contains(forbidden),
            "private page shows {forbidden}"
        );
    }
    assert_eq!(s.submit(b, key, input("b")).await.status, 200);

    let report = s.get(&format!("/r/{a}/report")).await;
    assert_eq!(report.page(), "report");
    let body = report.body.replace(a.as_str(), "");
    assert!(body.contains("가구주 30대 가구 중 합친 순자산 위치"));
    assert!(body.contains("추정(공표통계 기반)"));
    // Both pages print one short line that links to the KOSIS table, and keep the other parts
    // of the six-part attribution in a disclosure.
    // askama writes the url's & as &#38;.
    let url = "https://kosis.kr/statHtml/statHtml.do?orgId=101&#38;tblId=DT_1HDAAA21";
    for page in [&private_a.body, &body] {
        assert!(page.contains("출처 · 국가데이터처 「가계금융복지조사」 2026 ·"));
        assert!(page.contains(&format!(
            r#"<a href="{url}" target="_blank" rel="noopener noreferrer">KOSIS DT_1HDAAA21<span class="sr-only">"#
        )));
        assert!(page.contains("<summary>출처 자세히</summary>"));
        for part in [
            "<dt>작성기관</dt><dd>국가데이터처·금융감독원·한국은행</dd>",
            "<dt>조사명</dt><dd>「가계금융복지조사」 2026년, 2026-03-31 기준 자산</dd>",
            "<dt>통계표</dt><dd>「순자산, 가구소득의 분위별 평균, 점유율 및 경계값 외 4개 표」</dd>",
            "<dt>자료갱신일</dt><dd>2026-12-03</dd>",
            "<dt>조회일</dt><dd>2026-12-11</dd>",
            &format!(
                r#"<dt>URL</dt><dd><a href="{url}" target="_blank" rel="noopener noreferrer">{url}<span class="sr-only"> 새 창에서 열기</span></a></dd>"#
            ),
        ] {
            assert!(page.contains(part), "the source lacks {part}");
        }
    }
    for forbidden in [
        "부부",
        "1인 가구",
        "big-num",
        &format!("상위 {}%", expected_a.top_percent),
        "18,200",
        "182000000",
        "95000000",
    ] {
        assert!(!body.contains(forbidden), "the report shows {forbidden}");
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn an_expired_room_says_it_has_ended(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let overdue = s.create().await;
    assert_eq!(
        s.submit(&overdue.a, &overdue.key, input("a")).await.status,
        200
    );
    sqlx::query("UPDATE rooms SET created_at = now() - interval '8 days' WHERE id = $1")
        .bind(overdue.id)
        .execute(&s.pool)
        .await
        .unwrap();
    let first_view = s.get(&format!("/r/{}", overdue.b)).await;
    assert_eq!(first_view.page(), "expired");
    assert_eq!(
        sealed_rows(&s.pool, overdue.id).await,
        0,
        "the ended page says the input is gone"
    );
    for path in [
        format!("/r/{}", overdue.b),
        format!("/r/{}/report", overdue.a),
        format!("/r/{}/input", overdue.b),
        format!("/r/{}/invite", overdue.a),
    ] {
        let reply = s.get(&path).await;
        assert_eq!((reply.status, reply.page()), (200, "expired"), "{path}");
        assert!(reply.body.contains("마감됐어요"));
        assert!(reply.body.contains("새 방 만들기"));
    }
    assert_eq!(
        s.get(&format!("/api/r/{}/status", overdue.b)).await.json(),
        json!({ "status": "EXPIRED" })
    );
    let late = s.submit(&overdue.b, &overdue.key, input("b")).await;
    assert_eq!(
        (late.status, late.json()),
        (410, json!({ "error": "expired" }))
    );

    let store = verify::rooms::RoomStore::new(
        s.pool.clone(),
        std::sync::Arc::new(verify::rooms::EngineCompute::new(table())),
    );
    store
        .expire_due(time::OffsetDateTime::now_utc())
        .await
        .unwrap();
    let status: String = sqlx::query_scalar("SELECT status FROM rooms WHERE id = $1")
        .bind(overdue.id)
        .fetch_one(&s.pool)
        .await
        .unwrap();
    assert_eq!(status, "EXPIRED");
    assert_eq!(s.get(&format!("/r/{}", overdue.a)).await.page(), "expired");
}

/// A sweep in another request can hold the room's row lock when partner B opens the page. The
/// page waits for it, so the input is gone when the page says so, even if that sweep rolls back.
#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn the_ended_page_waits_for_a_sweep_that_holds_the_room(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    assert_eq!(s.submit(&room.a, &room.key, input("a")).await.status, 200);
    sqlx::query("UPDATE rooms SET created_at = now() - interval '8 days' WHERE id = $1")
        .bind(room.id)
        .execute(&s.pool)
        .await
        .unwrap();
    let mut sweep = s.pool.begin().await.unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *sweep)
        .await
        .unwrap();
    sqlx::query("SELECT id FROM rooms WHERE id = $1 FOR UPDATE")
        .bind(room.id)
        .execute(&mut *sweep)
        .await
        .unwrap();

    let path = format!("/r/{}", room.b);
    let page = s.get(&path);
    let release = async {
        for _ in 0..250 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(holder)
            .fetch_one(&s.pool)
            .await
            .unwrap();
            if waiting > 0 {
                sweep.rollback().await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the page never waited for the room's lock");
    };
    let (page, ()) = tokio::join!(page, release);
    assert_eq!(page.page(), "expired");
    assert_eq!(sealed_rows(&s.pool, room.id).await, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn the_key_never_reaches_a_log_line_or_a_stored_row(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    s.get(&format!("/r/{}", room.b)).await;
    assert_eq!(s.submit(&room.a, &room.key, input("a")).await.status, 200);
    let waiting = stored_rows(&s.pool, room.id).await;
    assert_eq!(s.submit(&room.b, &room.key, input("b")).await.status, 200);
    s.get(&format!("/r/{}", room.a)).await;
    let opened = stored_rows(&s.pool, room.id).await;

    assert!(waiting.contains("WAITING_FOR_PARTNER"), "{waiting}");
    for rows in [&waiting, &opened] {
        assert!(!rows.contains(&room.key), "a stored row holds the key");
    }
    let log = logs();
    assert!(
        log.contains("/api/r/{token}/submit"),
        "the request log is on: {log}"
    );
    assert!(!log.contains(&room.key), "a log line holds the key");
    for token in [&room.a, &room.b] {
        assert!(
            !log.contains(token.as_str()),
            "a log line holds a participant token"
        );
    }
}

/// Two submits by the same partner at once: only one response carries the percentile.
#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a_double_submit_shows_the_percentile_once(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    for _ in 0..5 {
        let room = s.create().await;
        let (first, second) = tokio::join!(
            s.submit(&room.a, &room.key, input("a")),
            s.submit(&room.a, &room.key, input("a"))
        );
        let shown = [&first, &second]
            .iter()
            .filter(|r| r.status == 200 && r.body.contains("big-num"))
            .count();
        assert_eq!(shown, 1, "{} {}", first.status, second.status);
        let refused = [&first, &second].iter().filter(|r| r.status == 409).count();
        assert_eq!(refused, 1);
        assert_eq!(sealed_rows(&s.pool, room.id).await, 1);
    }
}

/// Every radio value on the input page is an answer the engine accepts.
#[test]
fn every_radio_is_an_engine_answer() {
    let page = std::fs::read_to_string(repo_path("crates/app/templates/input.html")).unwrap();
    let mut groups = std::collections::BTreeMap::<String, usize>::new();
    for radio in page.split(r#"type="radio" name=""#).skip(1) {
        let (name, rest) = radio.split_once('"').unwrap();
        let value = rest.split(r#"value=""#).nth(1).unwrap();
        let value = &value[..value.find('"').unwrap()];
        let mut answer = input("a");
        answer[name] = json!(value);
        assert!(
            verify::rooms::PartnerInput::from_json(answer).is_ok(),
            "{name}={value} is not an engine answer"
        );
        *groups.entry(name.to_owned()).or_default() += 1;
    }
    assert_eq!(
        groups.into_iter().collect::<Vec<_>>(),
        [
            ("allowance_to_parents".to_owned(), 7),
            ("other_transfers".to_owned(), 7),
            ("rent_by_transfer".to_owned(), 7),
            ("sex".to_owned(), 2),
        ]
    );
}

/// The plan's wording rule: no page says 검증, 자산 확인, or 탈락.
#[test]
fn no_template_uses_a_banned_word() {
    let dir = repo_path("crates/app/templates");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for word in ["검증", "자산 확인", "탈락"] {
            assert!(!text.contains(word), "{} says {word}", path.display());
        }
        seen += 1;
    }
    assert!(seen >= 7);
}

async fn interest_rows(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM interest WHERE room_id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn the_clean_pass_button_keeps_one_row_per_room(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    let interest = |token: &str| format!("/api/r/{token}/interest");
    let early = s.send("POST", &interest(&room.a), None).await;
    assert_eq!(
        (early.status, early.json()),
        (409, json!({ "error": "not_opened" }))
    );
    assert_eq!(
        s.send("POST", &interest(&"0".repeat(64)), None)
            .await
            .status,
        404
    );
    assert_eq!(s.submit(&room.a, &room.key, input("a")).await.status, 200);
    assert_eq!(s.submit(&room.b, &room.key, input("b")).await.status, 200);

    let report = s.get(&format!("/r/{}", room.a)).await;
    assert_eq!(report.page(), "report");
    assert!(report.body.contains(r#"data-action="interest""#));
    assert!(report.body.contains("국세·지방세·건강보험료 체납"));
    assert!(
        report
            .body
            .contains("카드론·대출 연체와 신용점수는 보지 않아요")
    );
    let tier_at = report.body.find(r#"class="tier""#).unwrap();
    assert!(tier_at < report.body.find("data-interest-card").unwrap());

    for token in [&room.a, &room.a, &room.b] {
        assert_eq!(s.send("POST", &interest(token), None).await.status, 204);
    }
    assert_eq!(interest_rows(&s.pool, room.id).await, 1);
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'interest' ORDER BY ordinal_position",
    )
    .fetch_all(&s.pool)
    .await
    .unwrap();
    assert_eq!(columns, ["id", "room_id", "created_at"]);
}

async fn same_client(pool: &PgPool, id: Uuid) -> Option<bool> {
    sqlx::query_scalar(
        "SELECT same_client FROM room_events WHERE room_id = $1 AND event = 'SECOND_SUBMITTED'",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Opens a room with each partner's browser cookie, or none.
async fn open_with(s: &Server, cookie_a: Option<&str>, cookie_b: Option<&str>) -> Room {
    let header =
        |c: Option<&str>| c.map_or(String::new(), |c| format!("Cookie: vc_client={c}\r\n"));
    open_with_headers(s, &header(cookie_a), &header(cookie_b)).await
}

/// Opens a room with extra header lines on each partner's submit.
async fn open_with_headers(s: &Server, headers_a: &str, headers_b: &str) -> Room {
    let room = s.create().await;
    for (token, input, headers) in [
        (&room.a, input("a"), headers_a),
        (&room.b, input("b"), headers_b),
    ] {
        let body = json!({ "key": room.key, "level": "SELF_TYPED", "input": input });
        let reply = s
            .send_with(
                "POST",
                &format!("/api/r/{token}/submit"),
                Some(&body),
                headers,
            )
            .await;
        assert_eq!(reply.status, 200);
        if headers.contains("vc_client") && !headers.contains("X-Forwarded-For") && token == &room.a
        {
            let (mark, net): (Option<Vec<u8>>, Option<Vec<u8>>) = sqlx::query_as(
                "SELECT client_cookie_mark, client_net_mark FROM sealed_inputs WHERE room_id = $1",
            )
            .bind(room.id)
            .fetch_one(&s.pool)
            .await
            .unwrap();
            assert_eq!(mark.map(|m| m.len()), Some(32));
            assert_eq!(net, None, "the test server knows no client address");
        }
    }
    room
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn one_browser_submitting_both_seats_is_marked(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let page = s.get("/").await;
    let set = page.header("set-cookie").unwrap();
    assert!(set.starts_with("vc_client="), "{set}");
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax"),
        "{set}"
    );
    let known = s
        .send_with(
            "GET",
            "/",
            None,
            "Cookie: vc_client=0123456789abcdef0123456789abcdef\r\n",
        )
        .await;
    let renewed = known.header("set-cookie").unwrap();
    assert!(
        renewed.starts_with("vc_client=0123456789abcdef0123456789abcdef;"),
        "a known browser keeps its id: {renewed}"
    );

    let one = "0123456789abcdef0123456789abcdef";
    let two = "fedcba9876543210fedcba9876543210";
    let same = open_with(&s, Some(one), Some(one)).await;
    assert_eq!(same_client(&s.pool, same.id).await, Some(true));
    let other = open_with(&s, Some(one), Some(two)).await;
    assert_eq!(same_client(&s.pool, other.id).await, Some(false));
    let unknown = open_with(&s, None, Some(one)).await;
    assert_eq!(same_client(&s.pool, unknown.id).await, None);

    // Nothing stored holds the cookie, and no mark outlives the sealed input.
    for room in [&same, &other] {
        let rows = stored_rows(&s.pool, room.id).await;
        assert!(!rows.contains(one) && !rows.contains(two), "{rows}");
        assert_eq!(sealed_rows(&s.pool, room.id).await, 0);
    }
}

/// Behind a local proxy, one address and user agent counts as one client even when the cookies
/// differ, and another address does not.
#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn one_address_and_browser_behind_the_proxy_is_marked(pool: PgPool) {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
    let app = verify::http::app_with_options(
        pool.clone(),
        table(),
        AppServices {
            enclave: None,
            enclave_origin: None,
            public_origin: None,
            verified_checks: CheckKind::ALL.into_iter().collect(),
            gateway,
            verified_price_won: 9_900,
            approvals_per_person: 2,
            trusted_proxies: TrustedProxies::parse("127.0.0.1/32").unwrap(),
            enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
            result_retention_days: verify::config::DEFAULT_RESULT_RETENTION_DAYS,
            rate_limiter: None,
        },
    )
    .into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let s = Server { addr, pool };
    let client = |cookie: &str, ip: &str| {
        format!(
            "Cookie: vc_client={cookie}\r\nX-Forwarded-For: {ip}\r\nUser-Agent: test-phone/1\r\n"
        )
    };
    let one = "0123456789abcdef0123456789abcdef";
    let two = "fedcba9876543210fedcba9876543210";
    let same = open_with_headers(
        &s,
        &client(one, "198.51.100.4"),
        &client(two, "198.51.100.4"),
    )
    .await;
    assert_eq!(same_client(&s.pool, same.id).await, Some(true));
    let other = open_with_headers(
        &s,
        &client(one, "198.51.100.4"),
        &client(two, "203.0.113.9"),
    )
    .await;
    assert_eq!(same_client(&s.pool, other.id).await, Some(false));
    let rows = stored_rows(&s.pool, other.id).await;
    assert!(
        !rows.contains("198.51.100.4") && !rows.contains("test-phone"),
        "{rows}"
    );
}

/// The first submit's marks go with the sealed input when the room expires.
#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn no_mark_outlives_an_expired_room(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    let body = json!({ "key": room.key, "level": "SELF_TYPED", "input": input("a") });
    let reply = s
        .send_with(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&body),
            "Cookie: vc_client=0123456789abcdef0123456789abcdef\r\n",
        )
        .await;
    assert_eq!(reply.status, 200);
    let marks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sealed_inputs WHERE room_id = $1 AND client_cookie_mark IS NOT NULL",
    )
    .bind(room.id)
    .fetch_one(&s.pool)
    .await
    .unwrap();
    assert_eq!(marks, 1);
    sqlx::query("UPDATE rooms SET created_at = now() - interval '8 days' WHERE id = $1")
        .bind(room.id)
        .execute(&s.pool)
        .await
        .unwrap();
    assert_eq!(s.get(&format!("/r/{}", room.b)).await.page(), "expired");
    assert_eq!(sealed_rows(&s.pool, room.id).await, 0);
    let marks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sealed_inputs WHERE client_cookie_mark IS NOT NULL AND room_id = $1",
    )
    .bind(room.id)
    .fetch_one(&s.pool)
    .await
    .unwrap();
    assert_eq!(marks, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn verified_room_create_requires_enclave_and_self_typed_report_api_serves_opened_report(
    pool: PgPool,
) {
    let s = serve_on(pool, table()).await;
    let no_enclave = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await;
    assert_eq!(
        (no_enclave.status, no_enclave.json()),
        (503, json!({ "error": "enclave_unavailable" }))
    );

    let room = s.create().await;
    assert_eq!(s.submit(&room.a, &room.key, input("a")).await.status, 200);
    let early = s.get(&format!("/api/r/{}/report", room.a)).await;
    assert_eq!(
        (early.status, early.json()),
        (409, json!({ "error": "not_opened" }))
    );
    assert_eq!(s.submit(&room.b, &room.key, input("b")).await.status, 200);
    let opened = s.get(&format!("/api/r/{}/report", room.a)).await;
    assert_eq!(opened.status, 200);
    assert_eq!(opened.json()["status"], json!("OPENED"));
    assert_eq!(opened.json()["report"]["tier"], json!("STABLE"));
}

struct StubEnclave {
    ring: KeyRing,
    pinned: PinnedKey,
    table: PercentileTable,
    last_return_url: Mutex<Option<String>>,
    last_approvals: Mutex<Option<u8>>,
    last_spec: Mutex<Option<SessionSpec>>,
}

impl StubEnclave {
    fn new() -> Self {
        let keys = EnclaveKeys::ephemeral();
        let pinned = PinnedKey::from_verifying_key(keys.verifying_key());
        Self {
            ring: KeyRing::single(keys),
            pinned,
            table: table(),
            last_return_url: Mutex::new(None),
            last_approvals: Mutex::new(None),
            last_spec: Mutex::new(None),
        }
    }

    fn mint_custom_token(
        &self,
        room_id: Uuid,
        partner: enclave::Partner,
        checks: BTreeSet<CheckKind>,
        years: Vec<engine::YearFigures>,
        arrears: engine::Arrears,
        choice: enclave::DisclosureChoice,
    ) -> PartnerToken {
        let verified = engine::VerifiedInput {
            years: engine::Years::new(years).unwrap(),
            net_assets: engine::NetAssets::new(150_000_000).unwrap(),
            sex: engine::Sex::Female,
            birth_year: engine::BirthYear::new(1994).unwrap(),
            allowance_to_parents: engine::AllowanceToParents::None,
            rent_by_transfer: engine::RentByTransfer::From500kTo1m,
            other_transfers: engine::OtherTransfers::None,
            arrears,
        };
        let coarse = enclave::CoarseInput::from_verified(verified, &checks).unwrap();
        let now = UnixSeconds::now();
        let header = PartnerHeader {
            version: TOKEN_VERSION,
            room_id: enclave::RoomId::from_bytes(*room_id.as_bytes()),
            partner,
            level: VerifiedLevel::with_checks(checks),
            years_used: coarse.years_used(),
            issued_at: now,
            expires_at: UnixSeconds(now.0 + 3600),
        };
        PartnerToken::seal(self.ring.active(), &header, &coarse, choice).unwrap()
    }

    fn mint_partner_token(
        &self,
        room_id: Uuid,
        partner: enclave::Partner,
        checks: BTreeSet<CheckKind>,
    ) -> PartnerToken {
        let arrears = engine::Arrears {
            national_tax: if checks.contains(&CheckKind::NationalTax) {
                engine::Check::Clear
            } else {
                engine::Check::NotChecked
            },
            local_tax: if checks.contains(&CheckKind::LocalTax) {
                engine::Check::Clear
            } else {
                engine::Check::NotChecked
            },
            health_insurance: if checks.contains(&CheckKind::HealthInsurance) {
                engine::Check::Clear
            } else {
                engine::Check::NotChecked
            },
        };
        self.mint_custom_token(
            room_id,
            partner,
            checks,
            vec![
                engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
                engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
                engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
            ],
            arrears,
            enclave::DisclosureChoice::Hold,
        )
    }
}

impl EnclaveClient for StubEnclave {
    fn create_session<'a>(
        &'a self,
        _spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async move {
            Ok(OpenedSession {
                session_id: SessionId::generate(),
                expires_at: UnixSeconds(UnixSeconds::now().0 + 600),
            })
        })
    }

    fn create_web_session<'a>(
        &'a self,
        spec: &'a SessionSpec,
        return_url: &'a str,
        approvals_per_person: u8,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        *self.last_return_url.lock().unwrap() = Some(return_url.to_owned());
        *self.last_approvals.lock().unwrap() = Some(approvals_per_person);
        *self.last_spec.lock().unwrap() = Some(spec.clone());
        self.create_session(spec)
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

async fn serve_verified(
    pool: PgPool,
    enclave: Arc<StubEnclave>,
    checks: BTreeSet<CheckKind>,
    price_won: i64,
    approvals: u8,
) -> Server {
    serve_verified_with_origin(pool, enclave, checks, price_won, approvals, true).await
}

async fn serve_verified_with_origin(
    pool: PgPool,
    enclave: Arc<StubEnclave>,
    checks: BTreeSet<CheckKind>,
    price_won: i64,
    approvals: u8,
    pin_public_origin: bool,
) -> Server {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
    let app = verify::http::app_with_options(
        pool.clone(),
        table(),
        AppServices {
            enclave: Some(enclave),
            enclave_origin: Some("http://127.0.0.1:4999".into()),
            public_origin: pin_public_origin.then(|| format!("http://{addr}")),
            verified_checks: checks,
            gateway,
            verified_price_won: price_won,
            approvals_per_person: approvals,
            trusted_proxies: TrustedProxies::empty(),
            enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
            result_retention_days: verify::config::DEFAULT_RESULT_RETENTION_DAYS,
            rate_limiter: None,
        },
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Server { addr, pool }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn verified_signup_routes_consent_cap_and_unknown_field_rejection(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks.clone(), 12_500, 2).await;

    let home = s.get("/").await;
    assert_eq!((home.status, home.page()), (200, "start"));
    assert!(home.body.contains("무료 계산"));
    assert!(home.body.contains("간편인증 리포트"));
    assert!(home.body.contains("12,500원"));
    assert!(home.body.contains("같은 단계로 마쳐야"));

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await;
    assert_eq!(created.status, 201);
    let room = created.json();
    let room_id = Uuid::parse_str(room["room_id"].as_str().unwrap()).unwrap();
    let tok_a = room["token_a"].as_str().unwrap().to_owned();
    let tok_b = room["token_b"].as_str().unwrap().to_owned();
    let key = room["key"].as_str().unwrap().to_owned();

    assert_eq!(s.get(&format!("/r/{tok_a}/consent")).await.status, 303);
    assert_eq!(s.get(&format!("/r/{tok_b}")).await.status, 404);

    let paid = s
        .send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({
                "room_id": room_id.to_string(),
                "payment_key": "pk-p6-1",
                "amount_won": 12_500
            })),
        )
        .await;
    assert_eq!(paid.status, 200);

    let consent = s.get(&format!("/r/{tok_a}")).await;
    assert_eq!((consent.status, consent.page()), (200, "consent"));
    assert!(consent.body.contains("소득금액증명 (최근 3년)"));
    assert!(
        consent
            .body
            .contains("연말정산 카드·현금영수증 합계 (최근 3년)")
    );
    assert!(consent.body.contains("건강보험료 납부내역 (최근 3년)"));
    assert!(consent.body.contains("국세·지방세·건강보험료 체납 여부"));
    assert!(
        consent
            .body
            .contains("AI 비서는 인증을 대신할 수 없어요. 직접 눌러 주세요.")
    );
    assert!(consent.body.contains("최대 2번 승인해요"));
    for forbidden in ["검증", "자산 확인", "탈락", "연체", "카드론", "현금서비스"]
    {
        assert!(
            !consent.body.contains(forbidden),
            "consent leaked {forbidden}"
        );
    }
    assert_eq!(s.get(&format!("/r/{tok_a}/invite")).await.status, 303);
    assert_eq!(s.get(&format!("/r/{tok_a}/input")).await.status, 303);

    let bad_submit = s
        .send(
            "POST",
            &format!("/api/r/{tok_a}/submit"),
            Some(&json!({
                "key": key,
                "partner_token": "tok",
                "name": "테스트 steady",
                "phone": "01012345678"
            })),
        )
        .await;
    assert_eq!(
        (bad_submit.status, bad_submit.json()),
        (400, json!({ "error": "invalid_input" }))
    );

    let no_consent = s
        .send(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": false })),
        )
        .await;
    assert_eq!(no_consent.status, 400);

    for attempt in 1..=3 {
        let start = s
            .send(
                "POST",
                &format!("/api/r/{tok_a}/auth/start"),
                Some(&json!({ "consented": true })),
            )
            .await;
        assert_eq!(start.status, 200, "attempt {attempt}");
        assert!(
            start.json()["redirect_url"]
                .as_str()
                .unwrap()
                .starts_with("http://127.0.0.1:4999/s/")
        );
        let ret = s.get(&format!("/r/{tok_a}/return?e=cancelled")).await;
        assert_eq!((ret.status, ret.page()), (200, "return"));
        if attempt < 3 {
            assert!(ret.body.contains("다시 시도하기"));
        } else {
            assert!(ret.body.contains("시도 횟수를 모두 사용했어요"));
            assert!(!ret.body.contains("다시 시도하기"));
        }
    }
    let _ = s.get(&format!("/r/{tok_a}/return?e=cancelled")).await;
    let failed_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM room_events
         WHERE room_id = $1 AND event = 'AUTH_FAILED' AND partner = 'a' AND reason = 'cancelled'",
    )
    .bind(room_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_count, 3);

    let fourth = s
        .send(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true })),
        )
        .await;
    assert_eq!(
        (fourth.status, fourth.json()),
        (429, json!({ "error": "auth_limit_reached" }))
    );

    let token_a = enclave.mint_partner_token(room_id, enclave::Partner::A, checks.clone());
    let sub_a = s
        .send(
            "POST",
            &format!("/api/r/{tok_a}/submit"),
            Some(&json!({ "key": key, "partner_token": token_a.as_str() })),
        )
        .await;
    assert_eq!(sub_a.status, 200);
    assert_eq!(sub_a.json()["to"], json!("WAITING_FOR_PARTNER"));

    let invite = s.get(&format!("/r/{tok_a}/invite")).await;
    assert_eq!((invite.status, invite.page()), (200, "invite"));
    assert!(invite.body.contains("간편인증 리포트"));

    let join_b = s.get(&format!("/r/{tok_b}")).await;
    assert_eq!((join_b.status, join_b.page()), (200, "join"));
    assert!(join_b.body.contains("간편인증 리포트"));
    assert!(
        join_b
            .body
            .contains("같은 간편인증을 마쳐야 리포트가 열려요")
    );
    assert!(join_b.body.contains(&format!("/r/{tok_b}/consent")));

    let token_b = enclave.mint_partner_token(room_id, enclave::Partner::B, checks);
    let sub_b = s
        .send(
            "POST",
            &format!("/api/r/{tok_b}/submit"),
            Some(&json!({ "key": key, "partner_token": token_b.as_str() })),
        )
        .await;
    assert_eq!(sub_b.status, 200);
    assert_eq!(sub_b.json()["to"], json!("OPENED"));

    let priv_b = s.get(&format!("/r/{tok_b}/private")).await;
    assert_eq!((priv_b.status, priv_b.page()), (200, "private"));
    assert!(priv_b.body.contains("data-verified=\"true\""));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn consent_renders_dynamic_checks_and_approval_count(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks = BTreeSet::from([CheckKind::NationalTax, CheckKind::HealthInsurance]);
    let s = serve_verified(pool, enclave, checks, 9_900, 1).await;

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = created["room_id"].as_str().unwrap();
    let tok_a = created["token_a"].as_str().unwrap();
    assert_eq!(
        s.send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({ "room_id": room_id, "payment_key": "pk-dyn", "amount_won": 9_900 }))
        )
        .await
        .status,
        200
    );

    let consent = s.get(&format!("/r/{tok_a}/consent")).await;
    assert_eq!(consent.status, 200);
    assert!(consent.body.contains("국세·건강보험료 체납 여부"));
    assert!(!consent.body.contains("지방세"));
    assert!(consent.body.contains("최대 1번 승인해요"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn auth_start_rejects_untrusted_host_when_public_origin_unset(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s =
        serve_verified_with_origin(pool.clone(), enclave.clone(), checks, 9_900, 2, false).await;

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap();
    let tok_a = created["token_a"].as_str().unwrap().to_owned();
    assert_eq!(
        s.send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({ "room_id": room_id.to_string(), "payment_key": "pk-host", "amount_won": 9_900 }))
        )
        .await
        .status,
        200
    );

    for bad_host in [
        "evil.example",
        "evil.example:3000",
        "localhost.evil.example",
    ] {
        let reply = s
            .send_with_host(
                "POST",
                &format!("/api/r/{tok_a}/auth/start"),
                Some(&json!({ "consented": true })),
                bad_host,
                "",
            )
            .await;
        assert_eq!(
            (reply.status, reply.json()),
            (400, json!({ "error": "invalid_host" })),
            "host {bad_host} must be rejected"
        );
    }
    assert_eq!(*enclave.last_return_url.lock().unwrap(), None);
    let started: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM room_events WHERE room_id = $1 AND event = 'AUTH_STARTED'",
    )
    .bind(room_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(started, 0);

    let ok_v4 = s
        .send_with_host(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true })),
            "127.0.0.1:3000",
            "",
        )
        .await;
    assert_eq!(ok_v4.status, 200);
    assert_eq!(
        enclave.last_return_url.lock().unwrap().as_deref(),
        Some(format!("http://127.0.0.1:3000/r/{tok_a}/return").as_str())
    );

    let ok_v6 = s
        .send_with_host(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true })),
            "[::1]:3000",
            "",
        )
        .await;
    assert_eq!(ok_v6.status, 200);
    assert_eq!(
        enclave.last_return_url.lock().unwrap().as_deref(),
        Some(format!("http://[::1]:3000/r/{tok_a}/return").as_str())
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn return_error_after_submit_redirects_and_records_no_auth_failed(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks.clone(), 9_900, 2).await;

    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await
        .json();
    let room_id = Uuid::parse_str(created["room_id"].as_str().unwrap()).unwrap();
    let tok_a = created["token_a"].as_str().unwrap().to_owned();
    let tok_b = created["token_b"].as_str().unwrap().to_owned();
    let key = created["key"].as_str().unwrap().to_owned();

    assert_eq!(
        s.send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({ "room_id": room_id.to_string(), "payment_key": "pk-b2", "amount_won": 9_900 }))
        )
        .await
        .status,
        200
    );

    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{tok_a}/auth/start"),
            Some(&json!({ "consented": true }))
        )
        .await
        .status,
        200
    );

    let early_b = s.get(&format!("/r/{tok_b}/return?e=cancelled")).await;
    assert_eq!(early_b.status, 303);
    assert_eq!(
        early_b.header("location"),
        Some(format!("/r/{tok_b}").as_str())
    );

    let token_a = enclave.mint_partner_token(room_id, enclave::Partner::A, checks.clone());
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{tok_a}/submit"),
            Some(&json!({ "key": key, "partner_token": token_a.as_str() }))
        )
        .await
        .status,
        200
    );

    let after_a = s.get(&format!("/r/{tok_a}/return?e=cancelled")).await;
    assert_eq!(after_a.status, 303);
    assert_eq!(
        after_a.header("location"),
        Some(format!("/r/{tok_a}").as_str())
    );

    let store = RoomStore::new(pool.clone(), Arc::new(EngineCompute::new(table())));
    let attempts = store
        .record_auth_failed(
            RoomId(room_id),
            Partner::A,
            AuthFailReason::Cancelled,
            OffsetDateTime::now_utc(),
        )
        .await
        .unwrap();
    assert_eq!(attempts, 1);

    let failed_a: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM room_events
         WHERE room_id = $1 AND event = 'AUTH_FAILED' AND partner = 'a'",
    )
    .bind(room_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_a, 0);

    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{tok_b}/auth/start"),
            Some(&json!({ "consented": true }))
        )
        .await
        .status,
        200
    );
    let token_b = enclave.mint_partner_token(room_id, enclave::Partner::B, checks);
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{tok_b}/submit"),
            Some(&json!({ "key": key, "partner_token": token_b.as_str() }))
        )
        .await
        .status,
        200
    );

    let after_b = s.get(&format!("/r/{tok_b}/return?e=cancelled")).await;
    assert_eq!(after_b.status, 303);
    assert_eq!(
        after_b.header("location"),
        Some(format!("/r/{tok_b}").as_str())
    );

    let failed_total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM room_events WHERE room_id = $1 AND event = 'AUTH_FAILED'",
    )
    .bind(room_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_total, 0);
}

#[test]
fn p6_templates_have_no_forbidden_words_or_hardcoded_checks() {
    let dir = repo_path("crates/app/templates");
    for file in [
        "level.html",
        "start.html",
        "consent.html",
        "return.html",
        "invite.html",
        "join.html",
        "private.html",
        "checkout.html",
        "notice.html",
        "hold.html",
        "waiting.html",
    ] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        for banned in [
            "검증",
            "자산 확인",
            "탈락",
            "연체",
            "카드론",
            "현금서비스",
            "국세",
            "지방세",
            "체납",
        ] {
            assert!(
                !text.contains(banned),
                "{file} contains forbidden or hardcoded term {banned}"
            );
        }
        if matches!(
            file,
            "notice.html" | "hold.html" | "waiting.html" | "private.html"
        ) {
            assert!(
                !text.contains("건강보험료"),
                "{file} contains hardcoded term 건강보험료"
            );
        }
    }
}

async fn create_paid_verified_room(s: &Server, price_won: i64, pay_key: &str) -> Room {
    let created = s
        .send("POST", "/api/rooms", Some(&json!({ "level": "VERIFIED" })))
        .await;
    assert_eq!(created.status, 201);
    let room = created.json();
    let id = Uuid::parse_str(room["room_id"].as_str().unwrap()).unwrap();
    let paid = s
        .send(
            "POST",
            "/api/pay/confirm",
            Some(&json!({
                "room_id": id.to_string(),
                "payment_key": pay_key,
                "amount_won": price_won
            })),
        )
        .await;
    assert_eq!(paid.status, 200);
    Room {
        a: room["token_a"].as_str().unwrap().to_owned(),
        b: room["token_b"].as_str().unwrap().to_owned(),
        key: room["key"].as_str().unwrap().to_owned(),
        id,
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn hold_and_notice_hide_checks_and_support_reverify_clear(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool, enclave.clone(), checks.clone(), 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-p7-hold").await;

    let tok_a = enclave.mint_partner_token(room.id, enclave::Partner::A, checks.clone());
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );

    let tok_b_flagged = enclave.mint_custom_token(
        room.id,
        enclave::Partner::B,
        checks.clone(),
        vec![
            engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
            engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
            engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
        ],
        engine::Arrears {
            national_tax: engine::Check::Clear,
            local_tax: engine::Check::Found,
            health_insurance: engine::Check::Clear,
        },
        enclave::DisclosureChoice::Hold,
    );
    let sub_b = s
        .send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b_flagged.as_str() })),
        )
        .await;
    assert_eq!(
        (sub_b.status, sub_b.json()["to"].as_str()),
        (200, Some("HELD"))
    );

    for path in [format!("/r/{}", room.a), format!("/r/{}/report", room.a)] {
        let hold_page = s.get(&path).await;
        assert_eq!((hold_page.status, hold_page.page()), (200, "hold"));
        assert!(hold_page.body.contains("리포트가 잠시"));
        assert!(
            hold_page
                .body
                .contains("어느 쪽의 어떤 항목인지는 이 화면에 나오지 않아요")
        );
        let cleaned = hold_page.body.replace(room.a.as_str(), "");
        for leak in [
            "국세",
            "지방세",
            "건강보험료",
            "체납",
            "national_tax",
            "local_tax",
            "health_insurance",
            "partner_a",
            "partner_b",
            "FLAGGED",
            "42,000,000",
            "150,000,000",
        ] {
            assert!(!cleaned.contains(leak), "hold page leaked {leak}");
        }
    }
    assert_eq!(
        s.get(&format!("/api/r/{}/status", room.a)).await.json(),
        json!({ "status": "HELD" })
    );
    assert_eq!(
        s.get(&format!("/api/r/{}/report", room.a)).await.json(),
        json!({ "status": "HELD" })
    );

    let notice_page = s.get(&format!("/r/{}", room.b)).await;
    assert_eq!((notice_page.status, notice_page.page()), (200, "notice"));
    assert!(notice_page.body.contains("직접 이야기한 뒤 다시 진행하기"));
    assert!(
        notice_page
            .body
            .contains("지금 상태 그대로 공개하고 진행하기")
    );
    assert!(notice_page.body.contains("대기 중"));
    for leak in ["지방세", "local_tax", "체납", "연체", "카드론"] {
        assert!(
            !notice_page.body.contains(leak),
            "notice HTML leaked {leak}"
        );
    }

    let priv_b = s
        .send(
            "POST",
            &format!("/api/r/{}/private", room.b),
            Some(&json!({ "key": room.key })),
        )
        .await;
    assert_eq!(priv_b.status, 200);
    assert_eq!(priv_b.json()["failed_check_labels"], json!(["지방세 체납"]));

    let ret_b = s.get(&format!("/r/{}/return", room.b)).await;
    assert_eq!((ret_b.status, ret_b.page()), (200, "return"));
    assert!(ret_b.body.contains(r#"data-return-reverify="true""#));

    let tok_b_clear = enclave.mint_partner_token(room.id, enclave::Partner::B, checks);
    let rev_b = s
        .send(
            "POST",
            &format!("/api/r/{}/reverify", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b_clear.as_str() })),
        )
        .await;
    assert_eq!(
        (rev_b.status, rev_b.json()["to"].as_str()),
        (200, Some("OPENED"))
    );

    let rep_a = s.get(&format!("/r/{}/report", room.a)).await;
    assert_eq!((rep_a.status, rep_a.page()), (200, "report"));
    assert!(rep_a.body.contains("국세·지방세·건강보험료 체납 없음"));
    assert!(rep_a.body.contains("직접 입력 0개"));
    assert!(rep_a.body.contains("data-three-year-card"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn both_flagged_hold_moves_first_discloser_to_neutral_hold_until_both_disclose(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool, enclave.clone(), checks.clone(), 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-p7-both").await;

    let years = vec![
        engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
        engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
        engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
    ];
    let tok_a = enclave.mint_custom_token(
        room.id,
        enclave::Partner::A,
        checks.clone(),
        years.clone(),
        engine::Arrears {
            national_tax: engine::Check::Found,
            local_tax: engine::Check::Clear,
            health_insurance: engine::Check::Clear,
        },
        enclave::DisclosureChoice::Hold,
    );
    let tok_b = enclave.mint_custom_token(
        room.id,
        enclave::Partner::B,
        checks,
        years,
        engine::Arrears {
            national_tax: engine::Check::Clear,
            local_tax: engine::Check::Clear,
            health_insurance: engine::Check::Found,
        },
        enclave::DisclosureChoice::Hold,
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b.as_str() }))
        )
        .await
        .json()["to"],
        json!("HELD")
    );

    assert_eq!(s.get(&format!("/r/{}", room.a)).await.page(), "notice");
    assert_eq!(s.get(&format!("/r/{}", room.b)).await.page(), "notice");
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/private", room.a),
            Some(&json!({ "key": room.key }))
        )
        .await
        .json()["failed_check_labels"],
        json!(["국세 체납"])
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/private", room.b),
            Some(&json!({ "key": room.key }))
        )
        .await
        .json()["failed_check_labels"],
        json!(["건강보험료 체납"])
    );

    let disc_a = s
        .send(
            "POST",
            &format!("/api/r/{}/disclose", room.a),
            Some(&json!({ "key": room.key })),
        )
        .await;
    assert_eq!(
        (disc_a.status, disc_a.json()["to"].as_str()),
        (200, Some("HELD"))
    );
    assert_eq!(s.get(&format!("/r/{}", room.a)).await.page(), "hold");
    assert_eq!(s.get(&format!("/r/{}", room.b)).await.page(), "notice");

    let disc_b = s
        .send(
            "POST",
            &format!("/api/r/{}/disclose", room.b),
            Some(&json!({ "key": room.key })),
        )
        .await;
    assert_eq!(
        (disc_b.status, disc_b.json()["to"].as_str()),
        (200, Some("OPENED"))
    );

    let rep_a = s.get(&format!("/r/{}/report", room.a)).await;
    let rep_b = s.get(&format!("/r/{}/report", room.b)).await;
    assert_eq!((rep_a.page(), rep_b.page()), ("report", "report"));
    assert_eq!(
        rep_a.body.replace(room.a.as_str(), ""),
        rep_b.body.replace(room.b.as_str(), "")
    );
    assert!(rep_a.body.contains("국세 체납"));
    assert!(rep_a.body.contains("건강보험료 체납"));
    assert!(rep_a.body.contains("본인이 공개했어요"));
    assert!(rep_a.body.contains("지방세 체납 없음"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn verified_report_three_year_privacy_one_year_rising_and_self_typed_parity(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let subset_checks = BTreeSet::from([CheckKind::NationalTax, CheckKind::HealthInsurance]);
    let s = serve_verified(pool, enclave.clone(), subset_checks.clone(), 9_900, 2).await;

    let self_room = s.create().await;
    assert_eq!(
        s.submit(&self_room.a, &self_room.key, input("a"))
            .await
            .status,
        200
    );
    assert_eq!(
        s.submit(&self_room.b, &self_room.key, input("b"))
            .await
            .status,
        200
    );
    let self_rep = s.get(&format!("/r/{}/report", self_room.a)).await;
    assert_eq!((self_rep.status, self_rep.page()), (200, "report"));
    assert!(self_rep.body.contains("숫자 직접 입력 · 예상치"));
    assert!(self_rep.body.contains("data-interest-card"));
    for absent in [
        "data-three-year-card",
        "data-clean-pass-card",
        "최근 3년 흐름",
        "직접 입력 0개",
    ] {
        assert!(
            !self_rep.body.contains(absent),
            "self-typed report showed {absent}"
        );
    }

    let rising_room = create_paid_verified_room(&s, 9_900, "pk-p7-rising").await;
    let clear_subset = engine::Arrears {
        national_tax: engine::Check::Clear,
        local_tax: engine::Check::NotChecked,
        health_insurance: engine::Check::Clear,
    };
    let rising_years = vec![
        engine::YearFigures::new(2023, 36_000_000, 16_000_000).unwrap(),
        engine::YearFigures::new(2024, 48_000_000, 18_000_000).unwrap(),
        engine::YearFigures::new(2025, 62_000_000, 20_000_000).unwrap(),
    ];
    let tok_a = enclave.mint_custom_token(
        rising_room.id,
        enclave::Partner::A,
        subset_checks.clone(),
        rising_years.clone(),
        clear_subset,
        enclave::DisclosureChoice::Hold,
    );
    let tok_b = enclave.mint_custom_token(
        rising_room.id,
        enclave::Partner::B,
        subset_checks.clone(),
        rising_years,
        clear_subset,
        enclave::DisclosureChoice::Hold,
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", rising_room.a),
            Some(&json!({ "key": rising_room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", rising_room.b),
            Some(&json!({ "key": rising_room.key, "partner_token": tok_b.as_str() }))
        )
        .await
        .json()["to"],
        json!("OPENED")
    );

    let rising_rep = s.get(&format!("/r/{}/report", rising_room.a)).await;
    assert_eq!((rising_rep.status, rising_rep.page()), (200, "report"));
    let body = rising_rep.body.replace(rising_room.a.as_str(), "");
    assert!(body.contains("국세·건강보험료 체납 없음"));
    assert!(!body.contains("지방세"));
    assert!(body.contains("직접 입력 0개"));
    assert!(body.contains("늘고 있어요"));
    assert!(body.contains("trend-bars trend-rising"));
    assert!(!body.contains("style="));
    for forbidden in [
        "36,000,000",
        "48,000,000",
        "62,000,000",
        "3,600만",
        "4,800만",
        "6,200만",
        "150,000,000",
        "15,000만",
        "카드론",
        "연체",
        "현금서비스",
        "신혼집 예산권",
        "5년 뒤 추가 자산",
        "생활비 절감",
        "AI 비서에게 결과 보내기",
        "결과 카드 저장",
        "data-interest-card",
    ] {
        assert!(
            !body.contains(forbidden),
            "verified report leaked {forbidden}"
        );
    }

    let one_year_room = create_paid_verified_room(&s, 9_900, "pk-p7-1y").await;
    let tok_a_3y =
        enclave.mint_partner_token(one_year_room.id, enclave::Partner::A, subset_checks.clone());
    let tok_b_1y = enclave.mint_custom_token(
        one_year_room.id,
        enclave::Partner::B,
        subset_checks,
        vec![engine::YearFigures::new(2025, 42_000_000, 18_000_000).unwrap()],
        clear_subset,
        enclave::DisclosureChoice::Hold,
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", one_year_room.a),
            Some(&json!({ "key": one_year_room.key, "partner_token": tok_a_3y.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", one_year_room.b),
            Some(&json!({ "key": one_year_room.key, "partner_token": tok_b_1y.as_str() }))
        )
        .await
        .json()["to"],
        json!("OPENED")
    );
    let one_rep = s.get(&format!("/r/{}/report", one_year_room.a)).await;
    assert_eq!((one_rep.status, one_rep.page()), (200, "report"));
    assert!(one_rep.body.contains("1년 자료로 계산했어요"));
    for hidden in [
        "data-variation-word",
        "data-trend-word",
        "trend-bars",
        "늘고 있어요",
        "비슷해요",
        "줄고 있어요",
        "작아요",
        "보통",
        "커요",
    ] {
        assert!(
            !one_rep.body.contains(hidden),
            "one-year report showed {hidden}"
        );
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn expired_verified_report_token_shows_reopen_and_refreshes(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks.clone(), 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-p7-exp").await;

    let tok_a = enclave.mint_partner_token(room.id, enclave::Partner::A, checks.clone());
    let tok_b = enclave.mint_partner_token(room.id, enclave::Partner::B, checks);
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b.as_str() }))
        )
        .await
        .json()["to"],
        json!("OPENED")
    );

    let past_out = combine(
        &enclave.ring,
        &enclave.table,
        &tok_a,
        &tok_b,
        enclave::Disclosures::NONE,
        3600,
        UnixSeconds(UnixSeconds::now().0 - 7200),
    )
    .unwrap();
    assert!(!past_out.held);
    sqlx::query("UPDATE rooms SET report_token = $2 WHERE id = $1")
        .bind(room.id)
        .bind(past_out.report_token.as_str())
        .execute(&pool)
        .await
        .unwrap();

    let expired = s.get(&format!("/r/{}/report", room.a)).await;
    assert_eq!((expired.status, expired.page()), (410, "report"));
    assert!(expired.body.contains("data-report-expired"));
    assert!(expired.body.contains("다시 열기"));
    assert!(expired.body.contains(r#"data-action="refresh-report""#));

    let refreshed = s
        .send("POST", &format!("/api/r/{}/report/refresh", room.a), None)
        .await;
    assert_eq!(refreshed.status, 200);

    let active = s.get(&format!("/r/{}/report", room.a)).await;
    assert_eq!((active.status, active.page()), (200, "report"));
    assert!(active.body.contains("data-clean-pass-card"));
    assert!(active.body.contains("data-three-year-card"));
    assert!(!active.body.contains("data-report-expired"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn both_flagged_in_token_disclose_propagates_to_hold_state_and_neutral_hold(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks.clone(), 9_900, 2).await;
    let years = vec![
        engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
        engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
        engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
    ];
    let a_arrears = engine::Arrears {
        national_tax: engine::Check::Found,
        local_tax: engine::Check::Clear,
        health_insurance: engine::Check::Clear,
    };
    let b_arrears = engine::Arrears {
        national_tax: engine::Check::Clear,
        local_tax: engine::Check::Clear,
        health_insurance: engine::Check::Found,
    };

    let room = create_paid_verified_room(&s, 9_900, "pk-p7-in-token-a").await;
    let tok_a = enclave.mint_custom_token(
        room.id,
        enclave::Partner::A,
        checks.clone(),
        years.clone(),
        a_arrears,
        enclave::DisclosureChoice::Disclose,
    );
    let tok_b = enclave.mint_custom_token(
        room.id,
        enclave::Partner::B,
        checks.clone(),
        years.clone(),
        b_arrears,
        enclave::DisclosureChoice::Hold,
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    let second = s
        .send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b.as_str() })),
        )
        .await;
    assert_eq!(
        (
            second.status,
            second.json()["from"].as_str(),
            second.json()["to"].as_str()
        ),
        (200, Some("WAITING_FOR_PARTNER"), Some("HELD"))
    );

    let hold_state: Option<String> =
        sqlx::query_scalar("SELECT hold_state FROM rooms WHERE id = $1")
            .bind(room.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(hold_state.as_deref(), Some("DISCLOSED_A"));
    assert_eq!(s.get(&format!("/r/{}", room.a)).await.page(), "hold");
    assert_eq!(s.get(&format!("/r/{}", room.b)).await.page(), "notice");

    let disc_b = s
        .send(
            "POST",
            &format!("/api/r/{}/disclose", room.b),
            Some(&json!({ "key": room.key })),
        )
        .await;
    assert_eq!(
        (disc_b.status, disc_b.json()["to"].as_str()),
        (200, Some("OPENED"))
    );
    let rep_a = s.get(&format!("/r/{}/report", room.a)).await;
    let rep_b = s.get(&format!("/r/{}/report", room.b)).await;
    assert_eq!((rep_a.page(), rep_b.page()), ("report", "report"));
    assert!(rep_a.body.contains("국세 체납"));
    assert!(rep_a.body.contains("건강보험료 체납"));
    assert!(rep_a.body.contains("지방세 체납 없음"));

    let rev_room = create_paid_verified_room(&s, 9_900, "pk-p7-in-token-reverify").await;
    let tok_a_hold = enclave.mint_custom_token(
        rev_room.id,
        enclave::Partner::A,
        checks.clone(),
        years.clone(),
        a_arrears,
        enclave::DisclosureChoice::Hold,
    );
    let tok_b_hold = enclave.mint_custom_token(
        rev_room.id,
        enclave::Partner::B,
        checks.clone(),
        years.clone(),
        b_arrears,
        enclave::DisclosureChoice::Hold,
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", rev_room.a),
            Some(&json!({ "key": rev_room.key, "partner_token": tok_a_hold.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", rev_room.b),
            Some(&json!({ "key": rev_room.key, "partner_token": tok_b_hold.as_str() }))
        )
        .await
        .json()["to"],
        json!("HELD")
    );
    assert_eq!(s.get(&format!("/r/{}", rev_room.a)).await.page(), "notice");
    assert_eq!(s.get(&format!("/r/{}", rev_room.b)).await.page(), "notice");

    let tok_a_reverify_disclose = enclave.mint_custom_token(
        rev_room.id,
        enclave::Partner::A,
        checks,
        years,
        a_arrears,
        enclave::DisclosureChoice::Disclose,
    );
    let rev_a = s
        .send(
            "POST",
            &format!("/api/r/{}/reverify", rev_room.a),
            Some(
                &json!({ "key": rev_room.key, "partner_token": tok_a_reverify_disclose.as_str() }),
            ),
        )
        .await;
    assert_eq!(
        (rev_a.status, rev_a.json()["to"].as_str()),
        (200, Some("HELD"))
    );
    let rev_hold: Option<String> = sqlx::query_scalar("SELECT hold_state FROM rooms WHERE id = $1")
        .bind(rev_room.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rev_hold.as_deref(), Some("DISCLOSED_A"));
    assert_eq!(s.get(&format!("/r/{}", rev_room.a)).await.page(), "hold");
    assert_eq!(s.get(&format!("/r/{}", rev_room.b)).await.page(), "notice");
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn reverify_error_return_at_attempt_limit_links_back_to_notice(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks.clone(), 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-p7-ret-limit").await;

    let years = vec![
        engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
        engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
        engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
    ];
    let tok_a = enclave.mint_custom_token(
        room.id,
        enclave::Partner::A,
        checks.clone(),
        years,
        engine::Arrears {
            national_tax: engine::Check::Found,
            local_tax: engine::Check::Clear,
            health_insurance: engine::Check::Clear,
        },
        enclave::DisclosureChoice::Hold,
    );
    let tok_b = enclave.mint_partner_token(room.id, enclave::Partner::B, checks);
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b.as_str() }))
        )
        .await
        .json()["to"],
        json!("HELD")
    );

    for _ in 0..3 {
        sqlx::query(
            "INSERT INTO room_events (room_id, event, from_status, to_status, partner)
             VALUES ($1, 'AUTH_STARTED', 'HELD', 'HELD', 'a')",
        )
        .bind(room.id)
        .execute(&pool)
        .await
        .unwrap();
    }

    let ret = s.get(&format!("/r/{}/return?e=cancelled", room.a)).await;
    assert_eq!((ret.status, ret.page()), (200, "return"));
    assert!(ret.body.contains(r#"data-return-reverify="true""#));
    assert!(!ret.body.contains("다시 시도하기"));
    assert!(ret.body.contains(&format!(r#"data-go="/r/{}""#, room.a)));
    assert!(ret.body.contains("안내 화면으로 돌아가기"));
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn auth_start_pins_room_anchor_and_verified_partner_b_waits_for_a_before_consent(
    pool: PgPool,
) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool.clone(), enclave.clone(), checks, 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-anchor-and-join").await;

    let join_before_a = s.get(&format!("/r/{}", room.b)).await;
    assert_eq!((join_before_a.status, join_before_a.page()), (200, "join"));
    assert!(
        !join_before_a
            .body
            .contains(&format!("/r/{}/consent", room.b))
    );
    assert!(
        join_before_a
            .body
            .contains("초대한 분이 먼저 간편인증을 마치면 참여할 수 있어요")
    );

    let report_before_a = s.get(&format!("/r/{}/report", room.b)).await;
    assert_eq!(
        (report_before_a.status, report_before_a.page()),
        (200, "waiting")
    );
    assert!(
        !report_before_a
            .body
            .contains(&format!("/r/{}/consent", room.b))
    );
    assert!(
        report_before_a
            .body
            .contains("초대한 분이 먼저 간편인증을 마치면 참여할 수 있어요")
    );

    let paid_at: OffsetDateTime = sqlx::query_scalar("SELECT paid_at FROM rooms WHERE id = $1")
        .bind(room.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let started = s
        .send(
            "POST",
            &format!("/api/r/{}/auth/start", room.a),
            Some(&json!({ "consented": true })),
        )
        .await;
    assert_eq!(started.status, 200);
    let spec = enclave.last_spec.lock().unwrap().clone().expect("spec");
    assert_eq!(
        spec.room_anchor_at,
        Some(UnixSeconds(paid_at.unix_timestamp()))
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn held_notice_actions_start_disabled_without_needs_key(pool: PgPool) {
    let enclave = Arc::new(StubEnclave::new());
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let s = serve_verified(pool, enclave.clone(), checks.clone(), 9_900, 2).await;
    let room = create_paid_verified_room(&s, 9_900, "pk-notice-btn").await;

    let years = vec![
        engine::YearFigures::new(2023, 42_000_000, 18_000_000).unwrap(),
        engine::YearFigures::new(2024, 44_000_000, 18_500_000).unwrap(),
        engine::YearFigures::new(2025, 46_000_000, 19_000_000).unwrap(),
    ];
    let tok_a = enclave.mint_custom_token(
        room.id,
        enclave::Partner::A,
        checks.clone(),
        years,
        engine::Arrears {
            national_tax: engine::Check::Found,
            local_tax: engine::Check::Clear,
            health_insurance: engine::Check::Clear,
        },
        enclave::DisclosureChoice::Hold,
    );
    let tok_b = enclave.mint_partner_token(room.id, enclave::Partner::B, checks);
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.a),
            Some(&json!({ "key": room.key, "partner_token": tok_a.as_str() }))
        )
        .await
        .status,
        200
    );
    assert_eq!(
        s.send(
            "POST",
            &format!("/api/r/{}/submit", room.b),
            Some(&json!({ "key": room.key, "partner_token": tok_b.as_str() }))
        )
        .await
        .status,
        200
    );

    let notice = s.get(&format!("/r/{}", room.a)).await;
    assert_eq!((notice.status, notice.page()), (200, "notice"));
    assert!(notice.body.contains(r#"data-action="keep-hold" disabled>"#));
    assert!(notice.body.contains(r#"data-action="disclose" disabled>"#));
    assert!(
        !notice
            .body
            .contains(r#"data-action="disclose" data-needs-key"#)
    );
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn legal_pages_footer_retention_days_cookie_notice_and_copy_discipline(pool: PgPool) {
    capture_logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
    let app = verify::http::app_with_options(
        pool.clone(),
        table(),
        AppServices {
            enclave: None,
            enclave_origin: None,
            public_origin: None,
            verified_checks: CheckKind::ALL.into_iter().collect(),
            gateway,
            verified_price_won: 9_900,
            approvals_per_person: 2,
            trusted_proxies: TrustedProxies::empty(),
            enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
            result_retention_days: 14,
            rate_limiter: None,
        },
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let s = Server { addr, pool };

    for (path, expected_heading) in [
        ("/privacy", "개인정보처리방침"),
        ("/terms", "이용약관"),
        ("/refund", "환불정책"),
    ] {
        let resp = s.get(path).await;
        assert_eq!(resp.status, 200, "path {path}");
        assert!(resp.body.contains(expected_heading), "path {path}");
        assert!(resp.body.contains(r#"href="/privacy""#), "footer on {path}");
        assert!(resp.body.contains(r#"href="/terms""#), "footer on {path}");
        assert!(resp.body.contains(r#"href="/refund""#), "footer on {path}");
        assert!(resp.body.contains("vc_client"), "cookie notice on {path}");
        let csp = resp.header("content-security-policy").unwrap();
        assert!(!csp.contains("tosspayments"), "strict CSP on {path}");
    }

    let privacy = s.get("/privacy").await;
    assert!(privacy.body.contains("<strong>14일</strong>"));
    assert!(privacy.body.contains("CODEF"));
    assert!(privacy.body.contains("Toss Payments"));
    assert!(privacy.body.contains("국외로 이전하지"));

    let home = s.get("/").await;
    assert_eq!(home.status, 200);
    assert!(home.body.contains(r#"href="/privacy""#));
    assert!(home.body.contains(r#"href="/terms""#));
    assert!(home.body.contains(r#"href="/refund""#));
    assert!(home.body.contains(r#"data-action="ack-cookie""#));

    // Every page template inherits base.html (except the source fragment) and never claims credit-bureau checks.
    let templates_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("templates");
    for entry in std::fs::read_dir(&templates_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("html") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        for line in text.lines() {
            for forbidden in ["연체", "카드론", "현금서비스"] {
                if line.contains(forbidden) {
                    assert!(
                        line.contains("보지 않아요") || line.contains("조회하지 않아요"),
                        "template {name} must not claim {forbidden} as a check: {line}"
                    );
                }
            }
        }
        if !matches!(name.as_str(), "base.html" | "source.html" | "level.html") {
            assert!(
                text.contains(r#"{% extends "base.html" %}"#),
                "template {name} must extend base.html to show footer and cookie notice"
            );
        }
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn report_includes_2026_policy_loan_plan_and_kill_switch_purges_both_sides(pool: PgPool) {
    let s = serve_on(pool, table()).await;
    let room = s.create().await;
    assert_eq!(s.submit(&room.a, &room.key, input("a")).await.status, 200);
    assert_eq!(s.submit(&room.b, &room.key, input("b")).await.status, 200);

    let home = s.get("/home").await;
    assert_eq!(home.status, 200);
    assert!(home.body.contains("2026.12 월간 시황"));
    assert!(home.body.contains("6대 권역 전세·매매 적합도 한눈에 비교"));
    assert!(home.body.contains("data-market-json="));

    let rep_a = s.get(&format!("/r/{}/report", room.a)).await;
    assert_eq!((rep_a.status, rep_a.page()), (200, "report"));
    assert!(rep_a.body.contains("스트레스 DSR 3단계"));
    assert!(rep_a.body.contains("신혼전용 디딤돌"));
    assert!(rep_a.body.contains("6대 권역 전세·매매 적합도 한눈에 비교"));
    assert!(rep_a.body.contains("강남3구·용산"));
    assert!(rep_a.body.contains("수도권 역세권(6억↓)"));
    assert!(
        rep_a
            .body
            .contains("SH·LH 신혼·신생아 매입·전세임대 · 미리내집")
    );
    assert!(rep_a.body.contains("공시가격 126%"));
    assert!(rep_a.body.contains("data-sim-gift-split=\"single\""));
    assert!(rep_a.body.contains("data-action=\"purge-report\""));

    let purge = s
        .send("POST", &format!("/api/r/{}/purge", room.b), None)
        .await;
    assert_eq!(purge.status, 200);
    assert_eq!(purge.json()["purged"], json!(true));

    // After Kill Switch, neither Partner A nor Partner B can read the report anymore.
    let api_a = s.get(&format!("/api/r/{}/report", room.a)).await;
    let api_b = s.get(&format!("/api/r/{}/report", room.b)).await;
    assert_eq!(api_a.status, 410);
    assert_eq!(api_b.status, 410);
    let page_after = s.get(&format!("/r/{}/report", room.a)).await;
    assert_eq!(page_after.page(), "expired");
}
