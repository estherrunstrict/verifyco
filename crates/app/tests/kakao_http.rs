use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use enclave::{
    BoxFuture, CombineOutput, EnclaveKeys, Partner, PinnedKey, ReportToken, SessionSpec,
};
use engine::{CheckKind, PercentileTable};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use verify::config::{
    DEFAULT_APPROVALS_PER_PERSON, DEFAULT_ENCLAVE_DAILY_CAP, DEFAULT_RESULT_RETENTION_DAYS,
    DEFAULT_VERIFIED_PRICE_WON, KakaoConfig,
};
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::http::AppServices;
use verify::http::funnel::TrustedProxies;
use verify::payments::fake::FakeGateway;
use verify::payments::gateway::PaymentGateway;
use zeroize::Zeroizing;

const SYNTHETIC_TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");

fn table() -> PercentileTable {
    serde_json::from_str(SYNTHETIC_TABLE).unwrap()
}

struct DummyEnclave {
    key: PinnedKey,
}

impl DummyEnclave {
    fn new() -> Self {
        Self {
            key: EnclaveKeys::ephemeral().pinned(),
        }
    }
}

impl EnclaveClient for DummyEnclave {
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
        _token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>> {
        Box::pin(async { Err(EnclaveError::Transport) })
    }

    fn verifying_key(&self) -> &PinnedKey {
        &self.key
    }
}

struct TestResp {
    status: u16,
    headers: String,
    body: String,
}

impl TestResp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }

    fn header(&self, name: &str) -> Option<&str> {
        let prefix = format!("{}:", name.to_ascii_lowercase());
        self.headers.lines().find_map(|line| {
            let lower = line.to_ascii_lowercase();
            lower
                .starts_with(&prefix)
                .then(|| line[prefix.len()..].trim())
        })
    }
}

fn dechunk_if_needed(headers: &str, body: &str) -> String {
    let is_chunked = headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    if !is_chunked {
        return body.to_owned();
    }
    let mut rest = body;
    let mut out = String::new();
    while let Some((size_hex, after_size)) = rest.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_hex.trim(), 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        out.push_str(&after_size[..size]);
        rest = &after_size[size + 2..];
    }
    out
}

async fn send_http_with_headers(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&str>,
) -> TestResp {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let payload = body.unwrap_or("");
    let mut extra = String::new();
    for (k, v) in extra_headers {
        extra.push_str(&format!("{k}: {v}\r\n"));
    }
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, raw_body) = text.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    TestResp {
        status,
        headers: head.to_owned(),
        body: dechunk_if_needed(head, raw_body),
    }
}

async fn spawn_kakao_app(pool: PgPool, kakao: KakaoConfig) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
    let enclave: Option<Arc<dyn EnclaveClient>> =
        Some(Arc::new(DummyEnclave::new()) as Arc<dyn EnclaveClient>);
    let app = verify::http::app_with_kakao(
        pool,
        table(),
        AppServices {
            enclave,
            enclave_origin: Some("https://auth.verify.co".into()),
            public_origin: Some("https://verify.co".into()),
            verified_checks: CheckKind::ALL.into_iter().collect::<BTreeSet<_>>(),
            gateway,
            verified_price_won: DEFAULT_VERIFIED_PRICE_WON,
            approvals_per_person: DEFAULT_APPROVALS_PER_PERSON,
            trusted_proxies: TrustedProxies::empty(),
            enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
            result_retention_days: DEFAULT_RESULT_RETENTION_DAYS,
            rate_limiter: None,
        },
        kakao,
    )
    .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn partner_input(which: &str) -> Value {
    match which {
        "a" => json!({
            "net_assets": 182_000_000,
            "take_home_monthly": 3_400_000,
            "spending_monthly": 1_600_000,
            "sex": "female",
            "birth_year": 1993,
            "allowance_to_parents": "none",
            "rent_by_transfer": "none",
            "other_transfers": "none"
        }),
        _ => json!({
            "net_assets": 95_000_000,
            "take_home_monthly": 4_100_000,
            "spending_monthly": 1_900_000,
            "sex": "male",
            "birth_year": 1992,
            "allowance_to_parents": "none",
            "rent_by_transfer": "none",
            "other_transfers": "none"
        }),
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn kakao_skill_bot_creates_inapp_room_guards_pii_and_returns_banded_report(pool: PgPool) {
    let addr = spawn_kakao_app(
        pool,
        KakaoConfig {
            js_key: Some("kakao_js_test_123".into()),
            channel_public_id: Some("_fairprove".into()),
            bot_skill_secret: Some(Zeroizing::new("bot-secret-xyz".into())),
            ..KakaoConfig::default()
        },
    )
    .await;

    // 1. Launcher page renders cleanly with strict CSP.
    let launcher = send_http_with_headers(addr, "GET", "/kakao", &[], None).await;
    assert_eq!(launcher.status, 200);
    assert!(launcher.body.contains(r#"data-page="kakao""#));
    assert!(
        launcher
            .body
            .contains("https://pf.kakao.com/_fairprove/chat")
    );
    assert!(
        !launcher
            .header("content-security-policy")
            .unwrap()
            .contains("kakaocdn")
    );

    // 2. Skill endpoint enforces secret when configured, and allows cross-origin Kakao OpenBuilder POSTs.
    let unauth = send_http_with_headers(
        addr,
        "POST",
        "/api/kakao/skill",
        &[("Origin", "https://bot.kakao.com")],
        Some(r#"{"userRequest":{"utterance":"메뉴"}}"#),
    )
    .await;
    assert_eq!(unauth.status, 401);

    let skill_headers = [
        ("Origin", "https://bot.kakao.com"),
        ("x-kakao-skill-secret", "bot-secret-xyz"),
    ];

    // 3. Accidental 13-digit RRN in Kakao chat utterance is refused safely.
    let pii = send_http_with_headers(
        addr,
        "POST",
        "/api/kakao/skill",
        &skill_headers,
        Some(r#"{"userRequest":{"utterance":"930417-1234567"}}"#),
    )
    .await;
    assert_eq!(pii.status, 200);
    assert!(
        pii.body
            .contains("채팅창에는 주민번호나 연락처를 입력하지 마세요")
    );
    assert!(!pii.body.contains("930417"));

    // 4. Create a SELF_TYPED room via Kakao chatbot skill and complete both partners.
    let create_res = send_http_with_headers(
        addr,
        "POST",
        "/api/kakao/skill",
        &skill_headers,
        Some(
            &json!({
                "userRequest": { "utterance": "무료 계산 방 만들기" },
                "action": { "clientExtra": { "intent": "create_room", "level": "SELF_TYPED" } }
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(create_res.status, 200);
    let created_json = create_res.json();
    assert_eq!(created_json["version"], "2.0");
    let partner_a_url = created_json["template"]["outputs"][0]["carousel"]["items"][0]["buttons"]
        [0]["webLinkUrl"]
        .as_str()
        .unwrap();
    assert!(partner_a_url.contains("?inapp=kakao#"));

    // Extract token_a, key_hex, token_b from `https://verify.co/r/{token_a}?inapp=kakao#{key}.{token_b}`
    let (before_hash, after_hash) = partner_a_url.split_once('#').unwrap();
    let token_a = before_hash
        .split("/r/")
        .nth(1)
        .unwrap()
        .split('?')
        .next()
        .unwrap();
    let (key_hex, token_b) = after_hash.split_once('.').unwrap();

    // Submit Partner A & Partner B
    let sub_a = send_http_with_headers(
        addr,
        "POST",
        &format!("/api/r/{token_a}/submit"),
        &[("Origin", "https://verify.co")],
        Some(
            &json!({
                "key": key_hex,
                "level": "SELF_TYPED",
                "input": partner_input("a")
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(sub_a.status, 200);

    // Scoped KAKAO_INVITE_CSP is active on /r/{token_a}/invite when js_key is set.
    let inv_page =
        send_http_with_headers(addr, "GET", &format!("/r/{token_a}/invite"), &[], None).await;
    assert_eq!(inv_page.status, 200);
    assert!(
        inv_page
            .header("content-security-policy")
            .unwrap()
            .contains("https://t1.kakaocdn.net")
    );
    assert!(
        inv_page
            .body
            .contains(r#"data-kakao-js-key="kakao_js_test_123""#)
    );

    let sub_b = send_http_with_headers(
        addr,
        "POST",
        &format!("/api/r/{token_b}/submit"),
        &[("Origin", "https://verify.co")],
        Some(
            &json!({
                "key": key_hex,
                "level": "SELF_TYPED",
                "input": partner_input("b")
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(sub_b.status, 200);

    // 5. Chatbot `check_status` returns banded SharedReport itemCard with zero individual amounts.
    let status_res = send_http_with_headers(
        addr,
        "POST",
        "/api/kakao/skill",
        &skill_headers,
        Some(
            &json!({
                "userRequest": { "utterance": "합산 리포트 확인" },
                "action": { "clientExtra": { "intent": "check_status", "room_token": token_a } }
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status_res.status, 200);
    let status_json = status_res.json();
    let item_card = &status_json["template"]["outputs"][0]["itemCard"];
    assert_eq!(item_card["head"]["title"], "공동 2인 합산 예상 리포트");
    for leaked in [
        "182000000",
        "95000000",
        "3400000",
        "4100000",
        "18,200",
        "9,500",
    ] {
        assert!(!status_res.body.contains(leaked), "bot leaked {leaked}");
    }
    let _ = Partner::A;
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn ephemeral_alimtalk_dispatches_on_open_without_storing_phone_in_db(pool: PgPool) {
    // Spawn local mock AlimTalk webhook receiver.
    let hook_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_addr = hook_listener.local_addr().unwrap();
    let received_payloads: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&received_payloads);
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = hook_listener.accept().await {
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
            if let Some((_, body)) = raw.split_once("\r\n\r\n")
                && let Ok(val) = serde_json::from_str::<Value>(body)
            {
                captured.lock().unwrap().push(val);
            }
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });

    let addr = spawn_kakao_app(
        pool.clone(),
        KakaoConfig {
            alimtalk_webhook_url: Some(format!("http://{hook_addr}/alimtalk")),
            alimtalk_api_key: Some(Zeroizing::new("alim-key".into())),
            alimtalk_sender_key: Some("sender-fp".into()),
            alimtalk_template_code: Some("FAIRPROVE_REPORT_OPENED".into()),
            ..KakaoConfig::default()
        },
    )
    .await;

    let created = send_http_with_headers(
        addr,
        "POST",
        "/api/rooms",
        &[("Origin", "https://verify.co")],
        Some(r#"{"level":"SELF_TYPED"}"#),
    )
    .await
    .json();
    let room_id: uuid::Uuid = created["room_id"].as_str().unwrap().parse().unwrap();
    let token_a = created["token_a"].as_str().unwrap();
    let token_b = created["token_b"].as_str().unwrap();
    let key_hex = created["key"].as_str().unwrap();

    // Partner A submits and subscribes for AlimTalk completion alert.
    assert_eq!(
        send_http_with_headers(
            addr,
            "POST",
            &format!("/api/r/{token_a}/submit"),
            &[("Origin", "https://verify.co")],
            Some(
                &json!({
                    "key": key_hex,
                    "level": "SELF_TYPED",
                    "input": partner_input("a")
                })
                .to_string(),
            ),
        )
        .await
        .status,
        200
    );

    let sub_notify = send_http_with_headers(
        addr,
        "POST",
        &format!("/api/r/{token_a}/kakao/notify"),
        &[("Origin", "https://verify.co")],
        Some(r#"{"phone":"010-9876-5432"}"#),
    )
    .await;
    assert_eq!(sub_notify.status, 200);
    assert_eq!(sub_notify.json()["subscribed"], json!(true));

    // Verify ZERO phone digits exist anywhere in Postgres!
    for query in [
        "SELECT r::text FROM rooms r WHERE id = $1",
        "SELECT p::text FROM participants p WHERE room_id = $1",
        "SELECT s::text FROM sealed_inputs s WHERE room_id = $1",
        "SELECT e::text FROM room_events e WHERE room_id = $1",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query)
            .bind(room_id)
            .fetch_all(&pool)
            .await
            .unwrap();
        let joined = rows.join("\n");
        assert!(!joined.contains("98765432"), "DB stored phone in {query}");
    }

    // Partner B submits -> room opens -> AlimTalk fires immediately and wipes phone from RAM.
    assert_eq!(
        send_http_with_headers(
            addr,
            "POST",
            &format!("/api/r/{token_b}/submit"),
            &[("Origin", "https://verify.co")],
            Some(
                &json!({
                    "key": key_hex,
                    "level": "SELF_TYPED",
                    "input": partner_input("b")
                })
                .to_string(),
            ),
        )
        .await
        .status,
        200
    );

    let payloads = received_payloads.lock().unwrap().clone();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0]["to"], "01098765432");
    assert_eq!(payloads[0]["templateCode"], "FAIRPROVE_REPORT_OPENED");
    let mobile_link = payloads[0]["buttons"][0]["linkMobile"].as_str().unwrap();
    assert_eq!(
        mobile_link,
        format!("https://verify.co/r/{token_a}/report?inapp=kakao")
    );
    assert!(
        !mobile_link.contains(key_hex),
        "AlimTalk button link must never carry the room key"
    );
}
