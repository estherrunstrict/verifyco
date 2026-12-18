use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use enclave::{
    BoxFuture, CombineOutput, EnclaveKeys, OpenedPartnerToken, Partner, PinnedKey, ReportToken,
    SessionSpec, UnixSeconds,
};
use engine::{CheckKind, PercentileTable};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use verify::config::{
    DEFAULT_APPROVALS_PER_PERSON, DEFAULT_ENCLAVE_DAILY_CAP, DEFAULT_RESULT_RETENTION_DAYS,
    DEFAULT_VERIFIED_PRICE_WON,
};
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, OpenedSession};
use verify::http::AppServices;
use verify::http::funnel::TrustedProxies;
use verify::payments::fake::FakeGateway;
use verify::payments::gateway::PaymentGateway;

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
    body: String,
}

impl TestResp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

async fn send_http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> TestResp {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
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
        body: body.to_owned(),
    }
}

async fn spawn_a2a(pool: PgPool, with_enclave: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let gateway: Arc<dyn PaymentGateway> = Arc::new(FakeGateway::new(pool.clone(), "test-secret"));
    let enclave: Option<Arc<dyn EnclaveClient>> =
        with_enclave.then(|| Arc::new(DummyEnclave::new()) as Arc<dyn EnclaveClient>);
    let app = verify::http::app_with_options(
        pool,
        table(),
        AppServices {
            enclave,
            enclave_origin: with_enclave.then(|| "https://auth.verify.co".into()),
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
    )
    .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

fn rpc_body(id: i64, method: &str, params: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
    .to_string()
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn agent_card_discovery_and_alias_match_a2a_spec(pool: PgPool) {
    let addr = spawn_a2a(pool, true).await;

    for path in ["/.well-known/agent-card.json", "/.well-known/agent.json"] {
        let resp = send_http(addr, "GET", path, None).await;
        assert_eq!(resp.status, 200, "path {path}");
        let card = resp.json();
        assert_eq!(card["protocolVersion"], "0.3.0");
        assert_eq!(card["url"], "https://verify.co/a2a/jsonrpc");
        assert_eq!(card["preferredTransport"], "JSONRPC");
        assert_eq!(card["metadata"]["humanAuthRequired"], true);
        assert_eq!(card["metadata"]["enclaveOrigin"], "https://auth.verify.co");
        assert_eq!(
            card["metadata"]["cleanPassChecks"],
            json!(["national_tax", "local_tax", "health_insurance"])
        );
        let skills = card["skills"].as_array().unwrap();
        assert_eq!(skills.len(), 2);
        for forbidden in ["연체", "카드론", "현금서비스"] {
            assert!(!resp.body.contains(forbidden));
        }
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a2a_rejects_personal_data_from_agents_and_enforces_human_boundary(pool: PgPool) {
    let addr = spawn_a2a(pool.clone(), true).await;

    for forbidden_payload in [
        json!({ "level": "VERIFIED", "identity": { "name": "홍길동" } }),
        json!({ "level": "SELF_TYPED", "net_assets": 150_000_000 }),
        json!({ "level": "SELF_TYPED", "income": 60_000_000 }),
        json!({ "level": "VERIFIED", "partner_token": "tok" }),
    ] {
        let body = rpc_body(
            1,
            "message/send",
            json!({
                "message": {
                    "role": "user",
                    "parts": [{ "kind": "data", "data": forbidden_payload }]
                }
            }),
        );
        let resp = send_http(addr, "POST", "/a2a/jsonrpc", Some(&body)).await;
        assert_eq!(resp.status, 200);
        let j = resp.json();
        assert_eq!(j["error"]["code"], -32602);
        assert!(j["result"].is_null());
    }

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM rooms")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a2a_self_typed_end_to_end_returns_only_banded_shared_report(pool: PgPool) {
    let addr = spawn_a2a(pool, false).await;

    // 1. Propose SELF_TYPED room via A2A message/send.
    let propose = rpc_body(
        10,
        "message/send",
        json!({
            "message": {
                "role": "user",
                "parts": [{ "kind": "data", "data": { "level": "SELF_TYPED" } }]
            }
        }),
    );
    let r1 = send_http(addr, "POST", "/a2a/jsonrpc", Some(&propose)).await;
    assert_eq!(r1.status, 200);
    let task = &r1.json()["result"];
    assert_eq!(task["kind"], "task");
    assert_eq!(task["status"]["state"], "input-required");
    let task_id = task["id"].as_str().unwrap().to_owned();
    let data = &task["status"]["message"]["parts"][1]["data"];
    assert_eq!(data["level"], "SELF_TYPED");
    assert_eq!(data["human_auth_required"], true);
    let partner_a_url = data["partner_a_url"].as_str().unwrap();
    let partner_b_url = data["partner_b_url"].as_str().unwrap();

    // Extract key and token_b from the hand-off URLs as humans' browsers would.
    let (_base_a, frag_a) = partner_a_url.split_once('#').unwrap();
    let (key, token_b) = frag_a.split_once('.').unwrap();
    assert!(partner_b_url.ends_with(&format!("/r/{token_b}#{key}")));

    // 2. tasks/get before submission -> input-required, no artifacts.
    let g1 = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(11, "tasks/get", json!({ "id": task_id }))),
    )
    .await;
    assert_eq!(g1.json()["result"]["status"]["state"], "input-required");
    assert!(g1.json()["result"]["artifacts"].is_null());

    // 3. Partner A submits via browser API -> tasks/get returns working.
    let couple: Value =
        serde_json::from_str(include_str!("../../../fixtures/engine/couple-a.json")).unwrap();
    let sub_a = json!({
        "key": key,
        "level": "SELF_TYPED",
        "input": couple["a"]
    })
    .to_string();
    let sa = send_http(
        addr,
        "POST",
        &format!("/api/r/{task_id}/submit"),
        Some(&sub_a),
    )
    .await;
    assert_eq!(sa.status, 200);

    let g2 = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(12, "tasks/get", json!({ "id": task_id }))),
    )
    .await;
    assert_eq!(g2.json()["result"]["status"]["state"], "working");

    // 4. Partner B submits via browser API -> tasks/get returns completed + banded shared_report only.
    let sub_b = json!({
        "key": key,
        "level": "SELF_TYPED",
        "input": couple["b"]
    })
    .to_string();
    let sb = send_http(
        addr,
        "POST",
        &format!("/api/r/{token_b}/submit"),
        Some(&sub_b),
    )
    .await;
    assert_eq!(sb.status, 200);

    let g3 = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(13, "tasks/get", json!({ "id": task_id }))),
    )
    .await;
    assert_eq!(g3.status, 200);
    let done = &g3.json()["result"];
    assert_eq!(done["status"]["state"], "completed");
    let artifact = &done["artifacts"][0];
    assert_eq!(artifact["name"], "shared_report");
    let shared = &artifact["parts"][0]["data"]["shared"];
    assert!(shared["tier"].is_string());
    assert!(shared["estimated_monthly_savings"].is_object());
    assert!(shared["estimated_savings_rate"].is_object());

    // Zero raw amounts or single-person percentiles leak in the A2A response.
    let raw_a = couple["a"]["net_assets"].to_string();
    let raw_b = couple["b"]["net_assets"].to_string();
    for leaked in [raw_a.as_str(), raw_b.as_str(), "private"] {
        assert!(!g3.body.contains(leaked), "leaked {leaked} in {}", g3.body);
    }
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn a2a_verified_auth_required_errors_and_rate_limit(pool: PgPool) {
    let addr = spawn_a2a(pool, true).await;

    // Verified room returns auth-required pointing to /checkout + enclave_origin.
    let create_verified = rpc_body(
        20,
        "message/send",
        json!({
            "message": {
                "role": "user",
                "parts": [{ "kind": "text", "text": "Start a verified couple check" }]
            }
        }),
    );
    let r = send_http(addr, "POST", "/a2a/jsonrpc", Some(&create_verified)).await;
    assert_eq!(r.status, 200);
    let task = &r.json()["result"];
    assert_eq!(task["status"]["state"], "auth-required");
    let data = &task["status"]["message"]["parts"][1]["data"];
    assert_eq!(data["level"], "VERIFIED");
    assert!(
        data["partner_a_url"]
            .as_str()
            .unwrap()
            .contains("/checkout#")
    );
    assert_eq!(data["enclave_origin"], "https://auth.verify.co");

    // tasks/cancel refuses remote cancel cleanly (-32002).
    let cancel = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(21, "tasks/cancel", json!({ "id": task["id"] }))),
    )
    .await;
    assert_eq!(cancel.json()["error"]["code"], -32002);

    // Unknown method -> -32601; unknown task -> -32001; malformed JSON -> -32700.
    let bad_method = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(22, "tasks/unknown", json!({}))),
    )
    .await;
    assert_eq!(bad_method.json()["error"]["code"], -32601);

    let missing = send_http(
        addr,
        "POST",
        "/a2a/jsonrpc",
        Some(&rpc_body(23, "tasks/get", json!({ "id": "0".repeat(64) }))),
    )
    .await;
    assert_eq!(missing.json()["error"]["code"], -32001);

    let parse_err = send_http(addr, "POST", "/a2a/jsonrpc", Some("{not-json")).await;
    assert_eq!(parse_err.json()["error"]["code"], -32700);

    // Rate limit (10/hour per IP): 9 more succeed (total 10), 11th returns -32029.
    for i in 2..=10 {
        let ok = send_http(addr, "POST", "/a2a/jsonrpc", Some(&create_verified)).await;
        assert!(ok.json()["result"].is_object(), "call {i} should succeed");
    }
    let limited = send_http(addr, "POST", "/a2a/jsonrpc", Some(&create_verified)).await;
    assert_eq!(limited.json()["error"]["code"], -32029);

    // Keep unused enclave imports checked without dead_code warnings.
    let _ = (
        Partner::A,
        UnixSeconds::now(),
        std::marker::PhantomData::<OpenedPartnerToken>,
    );
}
