use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use enclave::{BoxFuture, CombineOutput, EnclaveKeys, PinnedKey, ReportToken, SessionSpec};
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
    headers_lower: String,
    body: String,
}

impl TestResp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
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
        headers_lower: head.to_ascii_lowercase(),
        body: body.to_owned(),
    }
}

async fn spawn_mcp(pool: PgPool, with_enclave: bool) -> SocketAddr {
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

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn mcp_discovery_handshake_notifications_and_batch_conform_to_spec(pool: PgPool) {
    let addr = spawn_mcp(pool, true).await;

    // 1. Well-known MCP discovery + A2A cross-link + strict copy discipline.
    let wk = send_http_with_headers(addr, "GET", "/.well-known/mcp.json", &[], None).await;
    assert_eq!(wk.status, 200);
    assert!(wk.headers_lower.contains("access-control-allow-origin: *"));
    let doc = wk.json();
    assert_eq!(doc["name"], "fairprove-mcp");
    assert_eq!(doc["transport"]["type"], "streamable-http");
    assert_eq!(doc["transport"]["endpoint"], "https://verify.co/mcp");
    assert_eq!(doc["authMethods"], json!(["kakao", "naver", "pass"]));
    assert_eq!(doc["tools"].as_array().unwrap().len(), 4);
    assert_eq!(doc["resources"].as_array().unwrap().len(), 3);
    assert_eq!(doc["prompts"].as_array().unwrap().len(), 2);
    for forbidden in ["연체", "카드론", "현금서비스", "검증", "자산 확인", "탈락"]
    {
        assert!(
            !wk.body.contains(forbidden),
            "forbidden term {forbidden} in mcp.json"
        );
    }

    let card = send_http_with_headers(addr, "GET", "/.well-known/agent-card.json", &[], None).await;
    assert_eq!(
        card.json()["metadata"]["mcpEndpointUrl"],
        "https://verify.co/mcp"
    );

    // 2. Stateless Streamable HTTP returns 405 on SSE-only GET /mcp so SDK clients use POST.
    let sse_probe = send_http_with_headers(
        addr,
        "GET",
        "/mcp",
        &[("Accept", "text/event-stream")],
        None,
    )
    .await;
    assert_eq!(sse_probe.status, 405);

    // 3. Cross-origin POST /mcp initialize + notifications/initialized (202 Accepted).
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "pickle-agent", "version": "1.0.0" }
        }
    })
    .to_string();
    let init_resp = send_http_with_headers(
        addr,
        "POST",
        "/mcp",
        &[("Origin", "https://external-agent.example")],
        Some(&init_body),
    )
    .await;
    assert_eq!(init_resp.status, 200);
    assert!(
        init_resp
            .headers_lower
            .contains("access-control-allow-origin: *")
    );
    let init_json = init_resp.json();
    assert_eq!(init_json["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init_json["result"]["serverInfo"]["name"], "fairprove-mcp");

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    })
    .to_string();
    let notif_resp = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&notif)).await;
    assert_eq!(notif_resp.status, 202);
    assert!(notif_resp.body.is_empty());

    // 4. Batch JSON-RPC over POST /mcp.
    let batch = json!([
        { "jsonrpc": "2.0", "id": 2, "method": "ping" },
        { "jsonrpc": "2.0", "id": 3, "method": "tools/list" },
        { "jsonrpc": "2.0", "id": 4, "method": "resources/list" },
        { "jsonrpc": "2.0", "id": 5, "method": "prompts/list" }
    ])
    .to_string();
    let batch_resp = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&batch)).await;
    assert_eq!(batch_resp.status, 200);
    let arr = batch_resp.json();
    assert_eq!(arr.as_array().unwrap().len(), 4);
    assert_eq!(arr[1]["result"]["tools"].as_array().unwrap().len(), 4);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn mcp_rejects_personal_and_per_partner_inputs_from_agents(pool: PgPool) {
    let addr = spawn_mcp(pool.clone(), true).await;

    for bad_args in [
        json!({ "level": "VERIFIED", "name": "홍길동" }),
        json!({ "level": "VERIFIED", "rrn": "9304171234567" }),
        json!({ "level": "SELF_TYPED", "net_assets": 200_000_000 }),
        json!({ "level": "SELF_TYPED", "partner_token": "tok" }),
    ] {
        let call = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "create_couple_room",
                "arguments": bad_args,
            }
        })
        .to_string();
        let resp = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&call)).await;
        assert_eq!(resp.status, 200);
        let j = resp.json();
        assert_eq!(j["result"]["isError"], true);
        assert!(
            j["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("forbidden_personal_data")
        );
    }

    // Per-partner fields are also rejected by simulate_couple_housing_budget.
    let bad_sim = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": {
            "name": "simulate_couple_housing_budget",
            "arguments": {
                "combined_net_assets_manwon": 20000,
                "combined_annual_income_manwon": 9000,
                "partner_a_income": 5000,
            }
        }
    })
    .to_string();
    let sim_resp = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&bad_sim)).await;
    assert_eq!(sim_resp.json()["result"]["isError"], true);

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM rooms")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "verify::MIGRATOR")]
async fn mcp_room_lifecycle_simulator_resources_and_prompts_preserve_privacy(pool: PgPool) {
    let addr = spawn_mcp(pool, false).await;

    // 1. Create SELF_TYPED room via MCP tool.
    let create_call = json!({
        "jsonrpc": "2.0",
        "id": 20,
        "method": "tools/call",
        "params": {
            "name": "create_couple_room",
            "arguments": { "level": "SELF_TYPED", "agent_id": "pickle-orchestrator" }
        }
    })
    .to_string();
    let r1 = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&create_call)).await;
    assert_eq!(r1.status, 200);
    let r1_json = r1.json();
    assert_eq!(r1_json["result"]["isError"], false);
    let created = &r1_json["result"]["structuredContent"];
    assert_eq!(created["level"], "SELF_TYPED");
    assert_eq!(
        created["pricing_policy"]["refund_after_single_completion_without_partner_won"],
        4000
    );
    let room_token = created["room_token"].as_str().unwrap().to_owned();
    let partner_a_url = created["partner_a_url"].as_str().unwrap();
    let (_base, frag) = partner_a_url.split_once('#').unwrap();
    let (key, token_b) = frag.split_once('.').unwrap();

    // 2. Humans submit privately via browser API; MCP get_couple_room_status returns only banded SharedReport.
    let couple: Value =
        serde_json::from_str(include_str!("../../../fixtures/engine/couple-a.json")).unwrap();
    for (tok, side) in [(room_token.as_str(), "a"), (token_b, "b")] {
        let sub = json!({
            "key": key,
            "level": "SELF_TYPED",
            "input": couple[side]
        })
        .to_string();
        let s = send_http_with_headers(
            addr,
            "POST",
            &format!("/api/r/{tok}/submit"),
            &[],
            Some(&sub),
        )
        .await;
        assert_eq!(s.status, 200);
    }

    let status_call = json!({
        "jsonrpc": "2.0",
        "id": 21,
        "method": "tools/call",
        "params": {
            "name": "get_couple_room_status",
            "arguments": { "room_token": room_token }
        }
    })
    .to_string();
    let st = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&status_call)).await;
    let st_json = st.json();
    assert_eq!(st_json["result"]["isError"], false);
    let st_data = &st_json["result"]["structuredContent"];
    assert_eq!(st_data["state"], "completed");
    assert!(st_data["shared_report"]["tier"].is_string());

    // Zero raw inputs leak into MCP output.
    let raw_a = couple["a"]["net_assets"].to_string();
    let raw_b = couple["b"]["net_assets"].to_string();
    assert!(!st.body.contains(raw_a.as_str()));
    assert!(!st.body.contains(raw_b.as_str()));

    // 3. Simulate low-equity starter ladder & mid-equity 24py regions via MCP.
    let sim_starter = json!({
        "jsonrpc": "2.0",
        "id": 22,
        "method": "tools/call",
        "params": {
            "name": "simulate_couple_housing_budget",
            "arguments": {
                "combined_net_assets_manwon": 5000,
                "combined_annual_income_manwon": 7200,
                "combined_monthly_savings_manwon": 250
            }
        }
    })
    .to_string();
    let sim1 = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&sim_starter)).await;
    let sim1_sc = &sim1.json()["result"]["structuredContent"];
    assert_eq!(
        sim1_sc["primary_recommendation_mode"],
        "STARTER_STEPPING_STONE_LADDER"
    );
    assert!(
        sim1_sc["starter_stepping_stone_ladder"]["countdown_to_metro_24py_jeonse"]
            ["estimated_months_at_current_savings"]
            .as_i64()
            .unwrap()
            > 0
    );

    // 4. Resources & Prompts read cleanly.
    let res_call = json!({
        "jsonrpc": "2.0",
        "id": 23,
        "method": "resources/read",
        "params": { "uri": "fairprove://policy/privacy-and-refund" }
    })
    .to_string();
    let res_out = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&res_call)).await;
    assert!(
        res_out.json()["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("5900")
    );

    let prompt_call = json!({
        "jsonrpc": "2.0",
        "id": 24,
        "method": "prompts/get",
        "params": {
            "name": "propose_pre_marriage_finance_talk",
            "arguments": { "tone": "가벼운형", "level": "VERIFIED" }
        }
    })
    .to_string();
    let pr_out = send_http_with_headers(addr, "POST", "/mcp", &[], Some(&prompt_call)).await;
    assert!(
        pr_out.json()["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("가벼운형")
    );
}
