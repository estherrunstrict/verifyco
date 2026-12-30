//! Agent-to-Agent (A2A) protocol discovery and JSON-RPC 2.0 endpoint (Phase 2).
//!
//! Preserves Verify.co's core privacy boundary (Decision 4): external agents can propose a
//! symmetric couple room and poll its lifecycle status, but humans always authenticate and enter
//! their own figures out-of-band. Only banded shared reports ever leave in A2A task artifacts.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine::{CheckKind, PercentileTable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::enclave::EnclaveClient;
use crate::http::funnel::ClientAddr;
use crate::http::limit::RateLimiter;
use crate::rooms::state::{BaseLevel, RoomStatus};
use crate::rooms::{
    DispatchCompute, EngineCompute, ParticipantToken, ReportRead, RoomError, RoomStore,
    VerificationLevel, check_kind_str,
};

const A2A_PROTOCOL_VERSION: &str = "0.3.0";
const A2A_BODY_LIMIT: usize = 16 * 1024;

const FORBIDDEN_AGENT_KEYS: &[&str] = &[
    "identity",
    "name",
    "user_name",
    "username",
    "birth_date",
    "birth_year",
    "phone",
    "phone_no",
    "rrn",
    "income",
    "take_home",
    "net_assets",
    "spend",
    "card_and_cash",
    "health_paid",
    "answers",
    "partner_token",
    "scrape",
];

#[derive(Clone)]
pub struct A2aState {
    pub store: RoomStore,
    pub enclave_enabled: bool,
    pub enclave_origin: Option<String>,
    pub public_origin: Option<String>,
    pub verified_checks: Arc<BTreeSet<CheckKind>>,
    pub rate_limiter: Arc<RateLimiter>,
}

impl A2aState {
    pub fn new(
        pool: PgPool,
        table: PercentileTable,
        enclave: Option<Arc<dyn EnclaveClient>>,
        enclave_origin: Option<String>,
        public_origin: Option<String>,
        verified_checks: BTreeSet<CheckKind>,
        rate_limiter: Arc<RateLimiter>,
    ) -> Self {
        let enclave_enabled = enclave.is_some();
        let compute = Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table)),
            enclave,
        ));
        Self {
            store: RoomStore::new(pool, compute),
            enclave_enabled,
            enclave_origin,
            public_origin,
            verified_checks: Arc::new(verified_checks),
            rate_limiter,
        }
    }
}

pub fn routes(state: A2aState) -> Router {
    Router::new()
        .route("/.well-known/agent-card.json", get(agent_card))
        .route("/.well-known/agent.json", get(agent_card))
        .route(
            "/a2a/jsonrpc",
            post(jsonrpc).layer(DefaultBodyLimit::max(A2A_BODY_LIMIT)),
        )
        .with_state(state)
}

fn resolved_origin(state: &A2aState, headers: &HeaderMap) -> String {
    if let Some(origin) = state.public_origin.as_deref() {
        return origin.trim_end_matches('/').to_owned();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .unwrap_or("127.0.0.1:3000");
    let scheme = if host.starts_with("127.0.0.1") || host.starts_with("localhost") {
        "http"
    } else {
        "https"
    };
    format!("{scheme}://{host}")
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

fn extract_agent_id(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("x-agent-id")?.to_str().ok()?.trim();
    if raw.is_empty() || raw.len() > 40 {
        return None;
    }
    raw.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        .then(|| raw.to_ascii_lowercase())
}

fn conversation_guide(level: BaseLevel) -> Value {
    match level {
        BaseLevel::Verified => json!({
            "handoff_note": "모바일·카카오톡 인앱 브라우저에서 열 때 링크 뒤 # 조각이 빠지지 않도록 전체 링크를 그대로 전달해 주세요.",
            "privacy_summary": [
                "서로의 연봉·잔고·연도별 개별 금액은 공개되지 않고 넓은 합산 구간만 함께 열려요.",
                "국세청·건보·위택스 공적자료 원본은 계산 직후 메모리에서 즉시 삭제돼요.",
                "두 사람이 똑같은 간편인증 단계를 마쳐야만 리포트가 동시에 열려요."
            ],
            "suggestions": [
                {
                    "tone": "담백형",
                    "text": "결혼 준비하면서 서로 통장 까는 건 부담스러우니까, 각자 숫자는 가리고 공적자료로 합산 저축 여력만 같이 보는 리포트가 있더라. 나 먼저 해둘게, 괜찮으면 편할 때 같이 봐볼래?"
                },
                {
                    "tone": "가벼운형",
                    "text": "신혼집 예산 감 잡으려고 FairProve 열어봤어. 연봉이나 잔고는 안 보이고 둘이 합쳐서 얼마나 모을 수 있는지 구간이랑 세금 클린 패스만 같이 나온대. 7일 안에 안 끝내면 자동 환불된대!"
                },
                {
                    "tone": "계획형",
                    "text": "결혼 전 가장 조심스러운 돈 이야기를 편하게 맞추고 싶어서 준비해 봤어. 민간 신용조회 없이 최근 3개년 소득·지출 기준 합산 구간만 동시에 열리는 방식이야. 내가 먼저 봉인해 두고 링크 보낼게."
                }
            ]
        }),
        BaseLevel::SelfTyped => json!({
            "handoff_note": "모바일·카카오톡 인앱 브라우저에서 열 때 링크 뒤 # 조각이 빠지지 않도록 전체 링크를 그대로 전달해 주세요.",
            "privacy_summary": [
                "직접 입력한 숫자는 상대방에게 보이지 않고 계산 직후 삭제돼요.",
                "가계금융복지조사 공표통계 기준 합산 순자산 4단계와 월 저축 예상치만 보여요.",
                "별도 회원가입이나 결제 없이 무료로 가볍게 맞춰볼 수 있어요."
            ],
            "suggestions": [
                {
                    "tone": "가벼운형",
                    "text": "결혼 준비 첫 대화로 가볍게 합산 구간만 맞춰보는 무료 계산기 찾았어. 서로 입력한 숫자는 안 보이고 둘이 합친 출발선만 나온대. 재미 삼아 같이 해볼래?"
                },
                {
                    "tone": "담백형",
                    "text": "구체적인 금액을 말하기 전에 우리 두 사람 합산 순자산이 어느 구간쯤인지 먼저 보자. 입력값은 저장되지 않고 동시에 열려."
                }
            ]
        }),
    }
}

async fn agent_card(State(state): State<A2aState>, headers: HeaderMap) -> Response {
    let origin = resolved_origin(&state, &headers);
    let checks: Vec<&'static str> = state
        .verified_checks
        .iter()
        .copied()
        .map(check_kind_str)
        .collect();
    let card = json!({
        "protocolVersion": A2A_PROTOCOL_VERSION,
        "name": "FairProve (Verify.co) Couple Report Agent",
        "description": "결혼 전 서로의 연봉과 잔고는 비공개로 두고, 공적자료로 합산 저축 여력과 클린 패스만 동시에 확인하는 무저장 커플 재무 리포트. Zero-storage couple financial compatibility and public-record Clean Pass report. Agents may propose a symmetric room and read banded shared results; humans always authenticate directly on the enclave origin.",
        "url": format!("{origin}/a2a/jsonrpc"),
        "preferredTransport": "JSONRPC",
        "version": env!("CARGO_PKG_VERSION"),
        "provider": {
            "organization": "FairProve (Verify.co)",
            "url": origin,
        },
        "documentationUrl": format!("{origin}/llms.txt"),
        "capabilities": {
            "streaming": false,
            "pushNotifications": false,
            "stateTransitionHistory": false,
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json", "text/plain"],
        "skills": [
            {
                "id": "propose_couple_check",
                "name": "Propose Symmetric Couple Check",
                "description": "Creates a couple room (VERIFIED or SELF_TYPED) and returns out-of-band hand-off URLs for both humans. Agents cannot submit identity, income, or answers.",
                "tags": ["finance", "couple", "marriage", "privacy", "zero-storage", "auth-required", "결혼준비", "재무대화", "커플재무", "비공개"],
                "examples": [
                    "결혼을 약속하기 전 연봉과 잔고는 비공개로 재무 상태를 확인하고 싶어",
                    "커플 합산 저축 여력과 국세·지방세·건강보험료 클린 패스를 확인하는 방을 만들어줘",
                    "Create a verified couple check room",
                    "Start a free self-typed couple calculation"
                ],
                "inputModes": ["application/json", "text/plain"],
                "outputModes": ["application/json", "text/plain"],
            },
            {
                "id": "check_room_status",
                "name": "Read Banded Couple Report Status",
                "description": "Checks the task lifecycle state of an existing room via tasks/get and returns only the banded SharedReport artifact once both humans complete.",
                "tags": ["status", "banded-report", "clean-pass", "합산리포트", "클린패스"],
                "examples": [
                    "방 토큰의 완료 상태와 합산 리포트 구간을 확인해줘",
                    "Check task status for room token"
                ],
                "inputModes": ["application/json"],
                "outputModes": ["application/json"],
            }
        ],
        "metadata": {
            "humanAuthRequired": true,
            "verifiedAvailable": state.enclave_enabled,
            "enclaveOrigin": state.enclave_origin,
            "cleanPassChecks": checks,
            "languages": ["ko", "en"],
            "region": "KR",
            "authMethods": ["kakao", "naver", "pass"],
            "estimatedMinutes": 3,
            "refundSummary": "인증 전 미완료 전액 자동 환불 · 1인 완료 후 미참여 시 파트너분 4,000원 자동 환불",
            "homeUrl": format!("{origin}/home"),
            "guideUrl": format!("{origin}/guide/pre-marriage-finance"),
            "llmsTxtUrl": format!("{origin}/llms.txt"),
            "mcpEndpointUrl": format!("{origin}/mcp"),
            "mcpDiscoveryUrl": format!("{origin}/.well-known/mcp.json"),
            "privacyPolicyUrl": format!("{origin}/privacy"),
            "refundPolicyUrl": format!("{origin}/refund"),
        }
    });

    let mut resp = (StatusCode::OK, Json(card)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    resp
}

#[derive(Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct JsonRpcSuccess {
    jsonrpc: &'static str,
    id: Value,
    result: Value,
}

#[derive(Serialize)]
struct JsonRpcFailure {
    jsonrpc: &'static str,
    id: Value,
    error: JsonRpcErrorBody,
}

#[derive(Serialize)]
struct JsonRpcErrorBody {
    code: i32,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

fn rpc_ok(id: Value, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(JsonRpcSuccess {
            jsonrpc: "2.0",
            id,
            result,
        }),
    )
        .into_response()
}

fn rpc_err(id: Value, code: i32, message: &'static str, data: Option<Value>) -> Response {
    (
        StatusCode::OK,
        Json(JsonRpcFailure {
            jsonrpc: "2.0",
            id,
            error: JsonRpcErrorBody {
                code,
                message,
                data,
            },
        }),
    )
        .into_response()
}

fn contains_forbidden_key(value: &Value) -> Option<&'static str> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if let Some(&bad) = FORBIDDEN_AGENT_KEYS
                    .iter()
                    .find(|&&f| lower == f || lower.contains(f))
                {
                    return Some(bad);
                }
                if let Some(found) = contains_forbidden_key(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items.iter().find_map(contains_forbidden_key),
        _ => None,
    }
}

fn extract_requested_level(
    params: &Value,
    default_verified: bool,
) -> Result<BaseLevel, &'static str> {
    let parts = params
        .get("message")
        .and_then(|m| m.get("parts"))
        .and_then(Value::as_array);

    if let Some(parts) = parts {
        for part in parts {
            // Reject any attempt by an agent to submit personal identity or financial figures.
            if let Some(data) = part.get("data") {
                if contains_forbidden_key(data).is_some() {
                    return Err("forbidden_personal_data");
                }
                if let Some(level) = data.get("level").and_then(Value::as_str) {
                    return match level.trim().to_ascii_uppercase().as_str() {
                        "VERIFIED" => Ok(BaseLevel::Verified),
                        "SELF_TYPED" => Ok(BaseLevel::SelfTyped),
                        _ => Err("invalid_level"),
                    };
                }
            }
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                let lower = text.to_ascii_lowercase();
                if lower.contains("self_typed")
                    || lower.contains("self-typed")
                    || lower.contains("free")
                    || text.contains("직접")
                    || text.contains("무료")
                {
                    return Ok(BaseLevel::SelfTyped);
                }
                if lower.contains("verified") || text.contains("간편인증") {
                    return Ok(BaseLevel::Verified);
                }
            }
        }
    }

    if let Some(meta) = params.get("metadata")
        && contains_forbidden_key(meta).is_some()
    {
        return Err("forbidden_personal_data");
    }

    Ok(if default_verified {
        BaseLevel::Verified
    } else {
        BaseLevel::SelfTyped
    })
}

async fn jsonrpc(
    State(state): State<A2aState>,
    headers: HeaderMap,
    addr: ClientAddr,
    body: Bytes,
) -> Response {
    let req: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(req) => req,
        Err(_) => return rpc_err(Value::Null, -32700, "Parse error", None),
    };
    if req.jsonrpc != "2.0" {
        return rpc_err(req.id, -32600, "Invalid Request", None);
    }

    match req.method.as_str() {
        "message/send" | "SendMessage" => {
            handle_message_send(&state, &headers, addr, req.id, &req.params).await
        }
        "tasks/get" | "GetTask" => handle_tasks_get(&state, req.id, &req.params).await,
        "tasks/cancel" | "CancelTask" => rpc_err(
            req.id,
            -32002,
            "Task cannot be canceled remotely; uncompleted rooms expire and refund automatically after 7 days",
            None,
        ),
        _ => rpc_err(req.id, -32601, "Method not found", None),
    }
}

async fn handle_message_send(
    state: &A2aState,
    headers: &HeaderMap,
    addr: ClientAddr,
    id: Value,
    params: &Value,
) -> Response {
    let requested = match extract_requested_level(params, state.enclave_enabled) {
        Ok(level) => level,
        Err("forbidden_personal_data") => {
            return rpc_err(
                id,
                -32602,
                "Agents cannot submit personal identity or financial figures; the person must authenticate directly",
                Some(json!({ "reason": "human_auth_required" })),
            );
        }
        Err(_) => {
            return rpc_err(
                id,
                -32602,
                "Invalid params: level must be VERIFIED or SELF_TYPED",
                None,
            );
        }
    };

    let agent_id = extract_agent_id(headers);
    let level = match requested {
        BaseLevel::Verified => {
            if !state.enclave_enabled {
                return rpc_err(
                    id,
                    -32004,
                    "Verified rooms are unavailable on this server",
                    Some(json!({ "error": "verified_unavailable" })),
                );
            }
            if let Err(hit) = state.rate_limiter.check_verified_room_cap() {
                tracing::info!(
                    route = "/a2a/jsonrpc",
                    agent_id = agent_id.as_deref().unwrap_or("anonymous"),
                    "rate limited route=/a2a/jsonrpc"
                );
                return rpc_err(
                    id,
                    -32029,
                    "Daily verified session cap reached",
                    Some(json!({ "retry_after_secs": hit.retry_after_secs })),
                );
            }
            VerificationLevel::verified(state.verified_checks.iter().copied())
        }
        BaseLevel::SelfTyped => VerificationLevel::self_typed(),
    };

    if let Err(hit) = state.rate_limiter.check_room_create(addr.bucket_ip()) {
        tracing::info!(
            route = "/a2a/jsonrpc",
            agent_id = agent_id.as_deref().unwrap_or("anonymous"),
            "rate limited route=/a2a/jsonrpc"
        );
        return rpc_err(
            id,
            -32029,
            "Rate limit exceeded for room creation",
            Some(json!({ "retry_after_secs": hit.retry_after_secs })),
        );
    }

    let created = match state.store.create(&level).await {
        Ok(created) => created,
        Err(_) => return rpc_err(id, -32603, "Internal error", None),
    };
    tracing::info!(
        route = "/a2a/jsonrpc",
        agent_id = agent_id.as_deref().unwrap_or("anonymous"),
        level = match level.base {
            BaseLevel::Verified => "VERIFIED",
            BaseLevel::SelfTyped => "SELF_TYPED",
        },
        "a2a room proposed"
    );

    let origin = resolved_origin(state, headers);
    let token_a = created.token_a.to_hex();
    let token_b = created.token_b.to_hex();
    let key_hex = created.key.to_hex();
    let (task_state, entry_path, prompt_text) = match level.base {
        BaseLevel::Verified => (
            "auth-required",
            format!("/r/{token_a}/checkout"),
            "Verified couple room created. Open partner_a_url to complete checkout and human 간편인증 directly on the enclave origin, then share partner_b_url with your partner.",
        ),
        BaseLevel::SelfTyped => (
            "input-required",
            format!("/r/{token_a}"),
            "Self-typed couple room created. Open partner_a_url to enter your own figures privately, then share partner_b_url with your partner.",
        ),
    };

    let checks: Vec<&'static str> = level.checks.iter().copied().map(check_kind_str).collect();
    let task = json!({
        "id": token_a,
        "contextId": created.room_id.0.to_string(),
        "kind": "task",
        "status": {
            "state": task_state,
            "timestamp": now_rfc3339(),
            "message": {
                "messageId": format!("msg-{}", created.room_id.0),
                "role": "agent",
                "kind": "message",
                "parts": [
                    {
                        "kind": "text",
                        "text": prompt_text,
                    },
                    {
                        "kind": "data",
                        "data": {
                            "level": match level.base {
                                BaseLevel::Verified => "VERIFIED",
                                BaseLevel::SelfTyped => "SELF_TYPED",
                            },
                            "checks": checks,
                            "human_auth_required": true,
                            "partner_a_url": format!("{origin}{entry_path}#{key_hex}.{token_b}"),
                            "partner_b_url": format!("{origin}/r/{token_b}#{key_hex}"),
                            "enclave_origin": state.enclave_origin,
                            "conversation_guide": conversation_guide(level.base),
                        }
                    }
                ]
            }
        }
    });

    rpc_ok(id, task)
}

async fn handle_tasks_get(state: &A2aState, id: Value, params: &Value) -> Response {
    let Some(raw_id) = params.get("id").and_then(Value::as_str) else {
        return rpc_err(id, -32602, "Invalid params: missing task id", None);
    };
    let Some(token) = ParticipantToken::parse(raw_id) else {
        return rpc_err(id, -32001, "Task not found", None);
    };

    let seat = match state.store.seat(&token).await {
        Ok(Some(seat)) => seat,
        Ok(None) => return rpc_err(id, -32001, "Task not found", None),
        Err(_) => return rpc_err(id, -32603, "Internal error", None),
    };

    let now = OffsetDateTime::now_utc();
    let room_id = seat.view.id.0.to_string();
    let verified = seat.view.level.base == BaseLevel::Verified;

    let report_read = match state.store.read_report_by_token(&token, now).await {
        Ok(read) => read,
        Err(RoomError::UnknownToken) => return rpc_err(id, -32001, "Task not found", None),
        Err(_) => return rpc_err(id, -32603, "Internal error", None),
    };

    let (task_state, summary_text, artifacts) = match report_read {
        ReportRead::SelfTyped(shared) => (
            "completed",
            "Both partners completed. Returning banded shared report only.",
            Some(json!([{
                "artifactId": format!("report-{room_id}"),
                "name": "shared_report",
                "description": "Banded couple shared report (zero individual figures)",
                "parts": [{
                    "kind": "data",
                    "data": {
                        "level": "SELF_TYPED",
                        "shared": shared,
                    }
                }]
            }])),
        ),
        ReportRead::Verified(report) => (
            "completed",
            "Both partners completed verified checks. Returning banded shared report only.",
            Some(json!([{
                "artifactId": format!("report-{room_id}"),
                "name": "shared_report",
                "description": "Banded verified couple shared report (zero individual figures)",
                "parts": [{
                    "kind": "data",
                    "data": {
                        "level": "VERIFIED",
                        "shared": report.report,
                        "disclosed_checks": report.disclosed_checks,
                    }
                }]
            }])),
        ),
        ReportRead::Held => (
            "input-required",
            "Room is currently held awaiting direct human confirmation in the browser.",
            None,
        ),
        ReportRead::Expired => (
            "canceled",
            "Room expired without opening; any payment is refunded automatically.",
            None,
        ),
        ReportRead::TokenExpired | ReportRead::Swept => (
            "canceled",
            "Shared report has passed its retention window or needs refresh in the browser.",
            None,
        ),
        ReportRead::Waiting => match seat.view.status {
            RoomStatus::PendingPayment => (
                "auth-required",
                "Awaiting human checkout and 간편인증 on the enclave origin.",
                None,
            ),
            RoomStatus::Created if verified => (
                "auth-required",
                "Payment confirmed. Awaiting human 간편인증 from both partners.",
                None,
            ),
            RoomStatus::Created => (
                "input-required",
                "Awaiting private human input from both partners.",
                None,
            ),
            RoomStatus::WaitingForPartner => (
                "working",
                "One partner has finished; waiting for the other partner.",
                None,
            ),
            RoomStatus::Held => (
                "input-required",
                "Room is currently held awaiting direct human confirmation in the browser.",
                None,
            ),
            RoomStatus::Expired => ("canceled", "Room expired without opening.", None),
            RoomStatus::Opened => ("working", "Finalizing shared report.", None),
        },
    };

    let mut task = json!({
        "id": raw_id,
        "contextId": room_id,
        "kind": "task",
        "status": {
            "state": task_state,
            "timestamp": now_rfc3339(),
            "message": {
                "messageId": format!("status-{room_id}"),
                "role": "agent",
                "kind": "message",
                "parts": [{
                    "kind": "text",
                    "text": summary_text,
                }]
            }
        }
    });
    if let Some(arts) = artifacts {
        task["artifacts"] = arts;
    }

    rpc_ok(id, task)
}
