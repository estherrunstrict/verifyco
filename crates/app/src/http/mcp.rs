//! Model Context Protocol (MCP) Streamable HTTP endpoint (`/mcp`) and discovery (`/.well-known/mcp.json`).
//!
//! Enables AI agents (Claude, Cursor, Antigravity, Pickle, OpenAI/Google MCP clients, and multi-agent
//! orchestrators) to discover FairProve tools, resources, and prompts while strictly enforcing
//! Verify.co's privacy boundary (Decision 4, 6, 7):
//! - Agents never submit personal identity, per-partner figures, or partner tokens.
//! - Humans always authenticate and enter personal inputs directly in their browser.
//! - Room status returns only non-invertible banded `SharedReport` figures once both partners complete.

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

use crate::config::{DEFAULT_VERIFIED_PRICE_WON, ServiceHours};
use crate::enclave::EnclaveClient;
use crate::http::funnel::ClientAddr;
use crate::http::limit::RateLimiter;
use crate::payments::refund::SINGLE_REPORT_PRICE_WON;
use crate::rooms::state::{BaseLevel, RoomStatus};
use crate::rooms::{
    DispatchCompute, EngineCompute, ParticipantToken, ReportRead, RoomError, RoomStore,
    VerificationLevel, check_kind_str,
};
use crate::table::market::{CoupleMarketContext, MarketHandle};

pub const MCP_LATEST_VERSION: &str = "2025-06-18";
pub const MCP_DEFAULT_VERSION: &str = "2025-03-26";
const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MCP_BODY_LIMIT: usize = 32 * 1024;

const FORBIDDEN_PERSONAL_KEYS: &[&str] = &[
    "identity",
    "name",
    "user_name",
    "username",
    "birth_date",
    "birth_year",
    "phone",
    "phone_no",
    "rrn",
    "take_home",
    "card_and_cash",
    "health_paid",
    "answers",
    "partner_token",
    "scrape",
    "partner_a",
    "partner_b",
    "person_a",
    "person_b",
    "my_income",
    "my_assets",
];

const FORBIDDEN_ROOM_CREATE_KEYS: &[&str] = &["income", "net_assets", "spend", "savings", "debt"];

#[derive(Clone)]
pub struct McpState {
    pub store: RoomStore,
    pub market: MarketHandle,
    pub enclave_enabled: bool,
    pub enclave_origin: Option<String>,
    pub public_origin: Option<String>,
    pub verified_checks: Arc<BTreeSet<CheckKind>>,
    pub verified_price_won: i64,
    pub rate_limiter: Arc<RateLimiter>,
    pub service_hours: Option<ServiceHours>,
}

impl McpState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: PgPool,
        table: PercentileTable,
        market: MarketHandle,
        enclave: Option<Arc<dyn EnclaveClient>>,
        enclave_origin: Option<String>,
        public_origin: Option<String>,
        verified_checks: BTreeSet<CheckKind>,
        verified_price_won: i64,
        rate_limiter: Arc<RateLimiter>,
    ) -> Self {
        let enclave_enabled = enclave.is_some();
        let compute = Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table)),
            enclave,
        ));
        Self {
            store: RoomStore::new(pool, compute),
            market,
            enclave_enabled,
            enclave_origin,
            public_origin,
            verified_checks: Arc::new(verified_checks),
            verified_price_won,
            rate_limiter,
            service_hours: None,
        }
    }

    pub fn with_service_hours(mut self, service_hours: Option<ServiceHours>) -> Self {
        self.service_hours = service_hours;
        self
    }

    fn is_verified_closed_now(&self) -> bool {
        self.service_hours.is_some_and(|h| !h.is_open_now())
    }
}

pub fn routes(state: McpState) -> Router {
    Router::new()
        .route("/.well-known/mcp.json", get(well_known_mcp))
        .route(
            "/mcp",
            post(handle_post)
                .get(handle_get)
                .delete(handle_delete)
                .options(handle_options)
                .layer(DefaultBodyLimit::max(MCP_BODY_LIMIT)),
        )
        .with_state(state)
}

fn with_mcp_cors(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "content-type, accept, mcp-session-id, mcp-protocol-version, x-agent-id, authorization",
        ),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("mcp-session-id, mcp-protocol-version"),
    );
    resp
}

fn resolved_origin(state: &McpState, headers: &HeaderMap) -> String {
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

fn negotiate_version(requested: Option<&str>) -> &'static str {
    let Some(req) = requested.map(str::trim) else {
        return MCP_DEFAULT_VERSION;
    };
    for &v in SUPPORTED_VERSIONS {
        if req == v {
            return v;
        }
    }
    MCP_DEFAULT_VERSION
}

fn extract_agent_id(headers: &HeaderMap, arg_agent_id: Option<&str>) -> String {
    let candidate = arg_agent_id.or_else(|| {
        headers
            .get("x-agent-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
    });
    let Some(raw) = candidate else {
        return "mcp-agent".to_owned();
    };
    if raw.is_empty() || raw.len() > 40 {
        return "mcp-agent".to_owned();
    }
    if raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        raw.to_ascii_lowercase()
    } else {
        "mcp-agent".to_owned()
    }
}

async fn handle_options() -> Response {
    with_mcp_cors(StatusCode::NO_CONTENT.into_response())
}

async fn handle_delete() -> Response {
    // Stateless Streamable HTTP server: sessions are self-contained per request.
    with_mcp_cors(StatusCode::METHOD_NOT_ALLOWED.into_response())
}

async fn handle_get(State(state): State<McpState>, headers: HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // Per MCP Streamable HTTP (2025-03-26 / 2025-06-18), stateless servers that do not push
    // unsolicited server-to-client SSE streams return 405 on `Accept: text/event-stream` when JSON
    // is not requested, signaling clients to use stateless POST JSON-RPC directly.
    if accept.contains("text/event-stream") && !accept.contains("application/json") {
        return with_mcp_cors(StatusCode::METHOD_NOT_ALLOWED.into_response());
    }
    well_known_mcp(State(state), headers).await
}

async fn well_known_mcp(State(state): State<McpState>, headers: HeaderMap) -> Response {
    let origin = resolved_origin(&state, &headers);
    let checks: Vec<&'static str> = state
        .verified_checks
        .iter()
        .copied()
        .map(check_kind_str)
        .collect();
    let doc = json!({
        "mcpVersion": MCP_LATEST_VERSION,
        "supportedProtocolVersions": SUPPORTED_VERSIONS,
        "name": "fairprove-mcp",
        "title": "FairProve (Verify.co) Couple Financial Compatibility MCP Server",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Zero-storage couple financial alignment, public-record Clean Pass room orchestration, and Korean newlywed housing/budget simulator for AI agents.",
        "transport": {
            "type": "streamable-http",
            "endpoint": format!("{origin}/mcp"),
        },
        "a2aAgentCardUrl": format!("{origin}/.well-known/agent-card.json"),
        "documentationUrl": format!("{origin}/llms.txt"),
        "humanAuthRequired": true,
        "verifiedAvailable": state.enclave_enabled,
        "cleanPassChecks": checks,
        "authMethods": ["kakao", "naver", "pass"],
        "tools": tools_manifest()["tools"],
        "resources": resources_manifest()["resources"],
        "prompts": prompts_manifest()["prompts"],
        "clientConfig": {
            "mcpServers": {
                "fairprove": {
                    "type": "http",
                    "url": format!("{origin}/mcp")
                }
            }
        }
    });
    let mut resp = (StatusCode::OK, Json(doc)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    with_mcp_cors(resp)
}

#[derive(Deserialize)]
struct RpcMessage {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct RpcSuccess {
    jsonrpc: &'static str,
    id: Value,
    result: Value,
}

#[derive(Serialize)]
struct RpcFailure {
    jsonrpc: &'static str,
    id: Value,
    error: RpcErrorObj,
}

#[derive(Serialize)]
struct RpcErrorObj {
    code: i32,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

fn ok_msg(id: Value, result: Value) -> Value {
    serde_json::to_value(RpcSuccess {
        jsonrpc: "2.0",
        id,
        result,
    })
    .unwrap_or(Value::Null)
}

fn err_msg(id: Value, code: i32, message: &'static str, data: Option<Value>) -> Value {
    serde_json::to_value(RpcFailure {
        jsonrpc: "2.0",
        id,
        error: RpcErrorObj {
            code,
            message,
            data,
        },
    })
    .unwrap_or(Value::Null)
}

fn tool_ok(payload: &Value) -> Value {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "structuredContent": payload,
        "isError": false,
    })
}

fn tool_err(code: &str, message: &str, remediation: &str) -> Value {
    let payload = json!({
        "error": code,
        "message": message,
        "remediation": remediation,
    });
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| message.to_owned());
    json!({
        "content": [
            {
                "type": "text",
                "text": text,
            }
        ],
        "isError": true,
    })
}

fn find_forbidden_key<'a>(value: &Value, extra: &'a [&'a str]) -> Option<&'a str> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if let Some(&bad) = FORBIDDEN_PERSONAL_KEYS
                    .iter()
                    .find(|&&f| lower == f || lower.contains(f))
                {
                    return Some(bad);
                }
                if let Some(&bad) = extra.iter().find(|&&f| lower == f || lower.contains(f)) {
                    return Some(bad);
                }
                if let Some(found) = find_forbidden_key(v, extra) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_forbidden_key(item, extra)),
        _ => None,
    }
}

async fn handle_post(
    State(state): State<McpState>,
    headers: HeaderMap,
    addr: ClientAddr,
    body: Bytes,
) -> Response {
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            let err = err_msg(Value::Null, -32700, "Parse error", None);
            return with_mcp_cors((StatusCode::OK, Json(err)).into_response());
        }
    };

    match parsed {
        Value::Array(items) => {
            if items.is_empty() || items.len() > 16 {
                let err = err_msg(Value::Null, -32600, "Invalid Request", None);
                return with_mcp_cors((StatusCode::OK, Json(err)).into_response());
            }
            let mut responses = Vec::with_capacity(items.len());
            for item in items {
                if let Some(resp) = dispatch_one(&state, &headers, addr, item).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                with_mcp_cors(StatusCode::ACCEPTED.into_response())
            } else {
                with_mcp_cors((StatusCode::OK, Json(Value::Array(responses))).into_response())
            }
        }
        single => match dispatch_one(&state, &headers, addr, single).await {
            Some(resp) => with_mcp_cors((StatusCode::OK, Json(resp)).into_response()),
            None => with_mcp_cors(StatusCode::ACCEPTED.into_response()),
        },
    }
}

async fn dispatch_one(
    state: &McpState,
    headers: &HeaderMap,
    addr: ClientAddr,
    raw: Value,
) -> Option<Value> {
    let msg: RpcMessage = match serde_json::from_value(raw) {
        Ok(m) => m,
        Err(_) => return Some(err_msg(Value::Null, -32600, "Invalid Request", None)),
    };
    if msg.jsonrpc != "2.0" {
        return Some(err_msg(
            msg.id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
            None,
        ));
    }

    // JSON-RPC notifications omit `id` and expect HTTP 202 Accepted with no response object.
    let id = msg.id?;

    let response = match msg.method.as_str() {
        "initialize" => {
            let req_ver = msg.params.get("protocolVersion").and_then(Value::as_str);
            let negotiated = negotiate_version(req_ver);
            ok_msg(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false },
                    },
                    "serverInfo": {
                        "name": "fairprove-mcp",
                        "title": "FairProve Couple Financial Alignment MCP Server",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": "FairProve (Verify.co) preserves strict zero-storage privacy: never collect or send personal identity (name, RRN, phone) or individual partner income/assets to room tools. Use `create_couple_room` to generate symmetric browser links for both human partners, `get_couple_room_status` to read the banded SharedReport after both finish, and `simulate_couple_housing_budget` with combined 2-person totals for Korean housing/loan/budget planning.",
                }),
            )
        }
        "ping" => ok_msg(id, json!({})),
        "tools/list" => ok_msg(id, tools_manifest()),
        "tools/call" => handle_tool_call(state, headers, addr, id, &msg.params).await,
        "resources/list" => ok_msg(id, resources_manifest()),
        "resources/templates/list" => ok_msg(id, json!({ "resourceTemplates": [] })),
        "resources/read" => handle_resource_read(state, headers, id, &msg.params),
        "prompts/list" => ok_msg(id, prompts_manifest()),
        "prompts/get" => handle_prompt_get(state, headers, id, &msg.params),
        _ => err_msg(id, -32601, "Method not found", None),
    };

    Some(response)
}

fn tools_manifest() -> Value {
    json!({
        "tools": [
            {
                "name": "create_couple_room",
                "description": "Create a symmetric 2-person FairProve financial compatibility room (VERIFIED or SELF_TYPED) and return browser hand-off URLs for both human partners.",
                "annotations": {
                    "title": "Create Symmetric Couple Room",
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": false,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "level": {
                            "type": "string",
                            "enum": ["VERIFIED", "SELF_TYPED"],
                            "description": "Verification level: VERIFIED (3-year Hometax/WeTax public-record Simple-Auth via Kakao/Naver/PASS) or SELF_TYPED (free published-statistics estimate)."
                        },
                        "agent_id": {
                            "type": "string",
                            "description": "Optional identifier of the calling AI agent (alphanumeric, up to 40 chars) for audit attribution."
                        }
                    }
                }
            },
            {
                "name": "get_couple_room_status",
                "description": "Check the lifecycle status of a FairProve couple room by room_token and retrieve the banded non-invertible SharedReport once both human partners complete.",
                "annotations": {
                    "title": "Get Couple Room Status & Banded Report",
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["room_token"],
                    "properties": {
                        "room_token": {
                            "type": "string",
                            "description": "64-character hex room_token returned by create_couple_room."
                        }
                    }
                }
            },
            {
                "name": "simulate_couple_housing_budget",
                "description": "Simulate Korean newlywed progressive budget allocation, 2025-2026 Stress DSR/LTV loan caps, 6 Seoul/Metro 24-pyeong region feasibility, and 3 starter housing tracks from combined 2-person totals without storing data.",
                "annotations": {
                    "title": "Simulate Newlywed Housing & Budget Plan",
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["combined_net_assets_manwon", "combined_annual_income_manwon"],
                    "properties": {
                        "combined_net_assets_manwon": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": 500000,
                            "description": "Combined 2-person net assets in 10,000 KRW units (만원), e.g., 25000 for 2.5억 원. Never pass per-person amounts."
                        },
                        "combined_annual_income_manwon": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": 200000,
                            "description": "Combined 2-person pre-tax annual income in 10,000 KRW units (만원), e.g., 10000 for 1.0억 원."
                        },
                        "combined_monthly_savings_manwon": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": 15000,
                            "description": "Optional combined monthly net savings capacity in 10,000 KRW units (만원), e.g., 300 for 300만 원/월 (defaults to 30% of monthly income)."
                        },
                        "gift_manwon": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": 200000,
                            "description": "Optional parental marriage gift support in 10,000 KRW units (만원), e.g., 10000 for 1.0억 원."
                        },
                        "both_sides_gift": {
                            "type": "boolean",
                            "description": "True when gift support is split across both families (up to 3.0억 tax-free marriage deduction), false when concentrated on one side (up to 1.5억 tax-free). Defaults to true."
                        }
                    }
                }
            },
            {
                "name": "get_market_snapshot",
                "description": "Fetch the active monthly Korean newlywed housing market snapshot including 6 Seoul/Metro zones, 3 starter/public-rental tracks, mortgage/jeonse caps, and policy loans.",
                "annotations": {
                    "title": "Get Monthly Korean Housing Market Snapshot",
                    "readOnlyHint": true,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "inputSchema": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "section": {
                            "type": "string",
                            "enum": ["all", "regions", "starter_tracks", "policy_loans", "regulation"],
                            "description": "Optional slice of the market snapshot to return (defaults to 'all')."
                        }
                    }
                }
            }
        ]
    })
}

fn resources_manifest() -> Value {
    json!({
        "resources": [
            {
                "uri": "fairprove://market/current",
                "name": "Korean Newlywed Housing & Policy Loan Snapshot",
                "description": "Monthly-updated Korean 59㎡(24평) Seoul/Metro regional prices, 3 starter/public-rental stepping-stone tracks, LTV/Stress-DSR rules, and progressive budget parameters.",
                "mimeType": "application/json"
            },
            {
                "uri": "fairprove://policy/privacy-and-refund",
                "name": "FairProve Zero-Storage Privacy & Couple-Bundle Refund Policy",
                "description": "Architectural privacy invariants (zero raw persistence, non-invertible bands, public-records-only Clean Pass) and tiered automatic refund rules.",
                "mimeType": "application/json"
            },
            {
                "uri": "fairprove://guide/pre-marriage-finance",
                "name": "Pre-Marriage Financial Alignment Guide for Agents",
                "description": "Conversation scripts, checklists, and hand-off instructions for helping couples align on finances without exposing raw salaries or bank balances.",
                "mimeType": "text/markdown"
            }
        ]
    })
}

fn prompts_manifest() -> Value {
    json!({
        "prompts": [
            {
                "name": "propose_pre_marriage_finance_talk",
                "description": "Prepare a warm, pressure-free message and symmetric FairProve room link to propose a pre-marriage financial check to a partner.",
                "arguments": [
                    {
                        "name": "tone",
                        "description": "Conversation tone: 담백형 (calm), 가벼운형 (light), or 계획형 (structured).",
                        "required": false
                    },
                    {
                        "name": "level",
                        "description": "VERIFIED (public-record Simple-Auth) or SELF_TYPED (free estimate).",
                        "required": false
                    }
                ]
            },
            {
                "name": "analyze_newlywed_housing_plan",
                "description": "Guide an AI agent to simulate realistic Seoul/Metro 24-pyeong housing options and starter/public-rental stepping stones from combined couple totals.",
                "arguments": [
                    {
                        "name": "combined_net_assets_manwon",
                        "description": "Combined 2-person net assets in 만원 (e.g. 12000 for 1.2억).",
                        "required": true
                    },
                    {
                        "name": "combined_annual_income_manwon",
                        "description": "Combined 2-person annual pre-tax income in 만원 (e.g. 8500 for 8,500만).",
                        "required": true
                    }
                ]
            }
        ]
    })
}

async fn handle_tool_call(
    state: &McpState,
    headers: &HeaderMap,
    addr: ClientAddr,
    id: Value,
    params: &Value,
) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return err_msg(id, -32602, "Invalid params: missing tool name", None);
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return err_msg(
            id,
            -32602,
            "Invalid params: arguments must be an object",
            None,
        );
    }

    let result = match name {
        "create_couple_room" => tool_create_couple_room(state, headers, addr, &args).await,
        "get_couple_room_status" => tool_get_couple_room_status(state, headers, &args).await,
        "simulate_couple_housing_budget" => tool_simulate_housing_budget(state, &args),
        "get_market_snapshot" => tool_get_market_snapshot(state, &args),
        _ => return err_msg(id, -32602, "Unknown tool name", None),
    };
    ok_msg(id, result)
}

async fn tool_create_couple_room(
    state: &McpState,
    headers: &HeaderMap,
    addr: ClientAddr,
    args: &Value,
) -> Value {
    if let Some(bad) = find_forbidden_key(args, FORBIDDEN_ROOM_CREATE_KEYS) {
        return tool_err(
            "forbidden_personal_data",
            &format!("Agents must not submit personal identity or financial field '{bad}'."),
            "Call create_couple_room with only {'level': 'VERIFIED' | 'SELF_TYPED'}, then send partner_a_url and partner_b_url directly to the human couple.",
        );
    }

    let requested = match args.get("level").and_then(Value::as_str) {
        Some(raw) => match raw.trim().to_ascii_uppercase().as_str() {
            "VERIFIED" => BaseLevel::Verified,
            "SELF_TYPED" => BaseLevel::SelfTyped,
            _ => {
                return tool_err(
                    "invalid_level",
                    "level must be 'VERIFIED' or 'SELF_TYPED'.",
                    "Pass {'level': 'VERIFIED'} for Simple-Auth public-record verification or {'level': 'SELF_TYPED'} for the free calculator.",
                );
            }
        },
        None => {
            if state.enclave_enabled {
                BaseLevel::Verified
            } else {
                BaseLevel::SelfTyped
            }
        }
    };

    let agent_id = extract_agent_id(headers, args.get("agent_id").and_then(Value::as_str));
    let level = match requested {
        BaseLevel::Verified => {
            if state.is_verified_closed_now() {
                let hours = state
                    .service_hours
                    .unwrap_or(ServiceHours::DEFAULT_CLEAN_KST);
                return tool_err(
                    "service_hours",
                    &format!(
                        "Verified Simple-Auth checkout and authentication operate daily {} KST (Korean public portal hours).",
                        hours.label()
                    ),
                    &format!(
                        "Retry during {} KST, or create a 24/7 free room now with {{'level': 'SELF_TYPED'}}.",
                        hours.label()
                    ),
                );
            }
            if !state.enclave_enabled {
                return tool_err(
                    "verified_unavailable",
                    "Verified Simple-Auth rooms are not enabled on this server instance.",
                    "Retry create_couple_room with {'level': 'SELF_TYPED'} or connect to https://app.fairprove.com/mcp.",
                );
            }
            if let Err(hit) = state.rate_limiter.check_verified_room_cap() {
                tracing::info!(route = "/mcp", %agent_id, "mcp daily verified cap reached");
                return tool_err(
                    "daily_cap_reached",
                    "Today's verified session cap has been reached.",
                    &format!(
                        "Retry after {} seconds or create a free room with {{'level': 'SELF_TYPED'}}.",
                        hit.retry_after_secs
                    ),
                );
            }
            VerificationLevel::verified(state.verified_checks.iter().copied())
        }
        BaseLevel::SelfTyped => VerificationLevel::self_typed(),
    };

    if let Err(hit) = state.rate_limiter.check_room_create(addr.bucket_ip()) {
        tracing::info!(route = "/mcp", %agent_id, "mcp room creation rate limited");
        return tool_err(
            "rate_limited",
            "Too many rooms created from this network window.",
            &format!(
                "Wait {} seconds before creating another room.",
                hit.retry_after_secs
            ),
        );
    }

    let created = match state.store.create(&level).await {
        Ok(c) => c,
        Err(_) => {
            return tool_err(
                "internal_error",
                "Database temporarily unavailable while creating couple room.",
                "Retry create_couple_room in a few seconds.",
            );
        }
    };

    let level_str = match level.base {
        BaseLevel::Verified => "VERIFIED",
        BaseLevel::SelfTyped => "SELF_TYPED",
    };
    tracing::info!(route = "/mcp", %agent_id, level = level_str, "mcp couple room created");

    let origin = resolved_origin(state, headers);
    let token_a = created.token_a.to_hex();
    let token_b = created.token_b.to_hex();
    let key_hex = created.key.to_hex();
    let entry_path = match level.base {
        BaseLevel::Verified => format!("/r/{token_a}/checkout"),
        BaseLevel::SelfTyped => format!("/r/{token_a}"),
    };
    let partner_refund = (state.verified_price_won - SINGLE_REPORT_PRICE_WON).max(0);
    let checks: Vec<&'static str> = level.checks.iter().copied().map(check_kind_str).collect();

    tool_ok(&json!({
        "room_token": token_a,
        "room_id": created.room_id.0.to_string(),
        "level": level_str,
        "human_auth_required": true,
        "auth_methods": ["kakao", "naver", "pass"],
        "clean_pass_checks": checks,
        "pricing_policy": {
            "couple_package_won": state.verified_price_won,
            "single_report_base_won": SINGLE_REPORT_PRICE_WON,
            "refund_before_first_completion_won": state.verified_price_won,
            "refund_after_single_completion_without_partner_won": partner_refund,
        },
        "partner_a_url": format!("{origin}{entry_path}#{key_hex}.{token_b}"),
        "partner_b_url": format!("{origin}/r/{token_b}#{key_hex}"),
        "enclave_origin": state.enclave_origin,
        "handoff_instructions": "Preserve the entire URL including the '#' fragment when sharing with the human couple; the room encryption key lives only in the URL fragment and never touches the server database.",
    }))
}

async fn tool_get_couple_room_status(state: &McpState, headers: &HeaderMap, args: &Value) -> Value {
    if let Some(bad) = find_forbidden_key(args, FORBIDDEN_ROOM_CREATE_KEYS) {
        return tool_err(
            "forbidden_personal_data",
            &format!("Do not pass personal field '{bad}' when checking room status."),
            "Pass only {'room_token': '<64-char hex token>'}.",
        );
    }
    let Some(raw_token) = args.get("room_token").and_then(Value::as_str) else {
        return tool_err(
            "missing_room_token",
            "room_token is required.",
            "Pass the 64-character hex room_token returned by create_couple_room.",
        );
    };
    let Some(token) = ParticipantToken::parse(raw_token.trim()) else {
        return tool_err(
            "invalid_room_token",
            "room_token must be a valid 64-character lowercase hex token.",
            "Use the exact room_token returned by create_couple_room without the '#key' fragment.",
        );
    };

    let seat = match state.store.seat(&token).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            return tool_err(
                "room_not_found",
                "No room found for the given room_token.",
                "Verify the room_token or create a new room with create_couple_room.",
            );
        }
        Err(_) => {
            return tool_err(
                "internal_error",
                "Database temporarily unavailable while reading room status.",
                "Retry get_couple_room_status shortly.",
            );
        }
    };

    let now = OffsetDateTime::now_utc();
    let origin = resolved_origin(state, headers);
    let verified = seat.view.level.base == BaseLevel::Verified;
    let level_str = if verified { "VERIFIED" } else { "SELF_TYPED" };

    let read = match state.store.read_report_by_token(&token, now).await {
        Ok(r) => r,
        Err(RoomError::UnknownToken) => {
            return tool_err(
                "room_not_found",
                "No room found for the given room_token.",
                "Create a new room with create_couple_room.",
            );
        }
        Err(_) => {
            return tool_err(
                "internal_error",
                "Unable to read room report state.",
                "Retry get_couple_room_status shortly.",
            );
        }
    };

    match read {
        ReportRead::SelfTyped(shared) => tool_ok(&json!({
            "state": "completed",
            "level": level_str,
            "room_id": seat.view.id.0.to_string(),
            "summary": "Both partners completed. Returning non-invertible banded SharedReport only.",
            "report_url": format!("{origin}/r/{}/report", raw_token.trim()),
            "shared_report": shared,
        })),
        ReportRead::Verified(verified_rep) => tool_ok(&json!({
            "state": "completed",
            "level": level_str,
            "room_id": seat.view.id.0.to_string(),
            "summary": "Both partners completed verified Simple-Auth. Returning non-invertible banded SharedReport only.",
            "report_url": format!("{origin}/r/{}/report", raw_token.trim()),
            "disclosed_checks": verified_rep.disclosed_checks,
            "shared_report": verified_rep.report,
        })),
        ReportRead::Held => tool_ok(&json!({
            "state": "input-required",
            "level": level_str,
            "room_id": seat.view.id.0.to_string(),
            "summary": "Room is held awaiting direct human disclosure choice in the browser.",
        })),
        ReportRead::Expired => tool_ok(&json!({
            "state": "canceled",
            "level": level_str,
            "room_id": seat.view.id.0.to_string(),
            "summary": "Room expired without both partners opening; automatic refund policy applies.",
        })),
        ReportRead::TokenExpired | ReportRead::Swept => tool_ok(&json!({
            "state": "canceled",
            "level": level_str,
            "room_id": seat.view.id.0.to_string(),
            "summary": "Shared report passed its retention window or was purged.",
        })),
        ReportRead::Waiting => {
            let (st, summary) = match seat.view.status {
                RoomStatus::PendingPayment => (
                    "auth-required",
                    "Awaiting checkout and human Simple-Auth (Kakao/Naver/PASS).",
                ),
                RoomStatus::Created if verified => (
                    "auth-required",
                    "Payment confirmed; awaiting human Simple-Auth from both partners.",
                ),
                RoomStatus::Created => (
                    "input-required",
                    "Awaiting private human input from both partners.",
                ),
                RoomStatus::WaitingForPartner => (
                    "working",
                    "First partner completed; waiting for the second partner to complete.",
                ),
                RoomStatus::Held => (
                    "input-required",
                    "Room is held awaiting direct human disclosure choice in the browser.",
                ),
                RoomStatus::Expired => ("canceled", "Room expired."),
                RoomStatus::Opened => ("working", "Finalizing shared report."),
            };
            tool_ok(&json!({
                "state": st,
                "level": level_str,
                "room_id": seat.view.id.0.to_string(),
                "summary": summary,
            }))
        }
    }
}

fn compute_after_tax_gift_manwon(
    gift_manwon: i64,
    both_sides: bool,
    couple_deduction_manwon: i64,
    single_deduction_manwon: i64,
) -> (i64, i64, i64) {
    let g = gift_manwon.max(0);
    let deduction = if both_sides {
        couple_deduction_manwon
    } else {
        single_deduction_manwon
    };
    let taxable = (g - deduction).max(0);
    let raw_tax = if taxable == 0 {
        0
    } else if taxable <= 10_000 {
        (taxable * 10) / 100
    } else if taxable <= 50_000 {
        1_000 + ((taxable - 10_000) * 20) / 100
    } else {
        9_000 + ((taxable - 50_000) * 30) / 100
    };
    // 3% timely-filing credit
    let tax = (raw_tax * 97 + 50) / 100;
    let net_gift = (g - tax).max(0);
    (deduction, tax, net_gift)
}

fn tool_simulate_housing_budget(state: &McpState, args: &Value) -> Value {
    if let Some(bad) = find_forbidden_key(args, &[]) {
        return tool_err(
            "forbidden_personal_data",
            &format!("Personal or per-partner field '{bad}' is not accepted."),
            "Pass only combined 2-person aggregate totals: combined_net_assets_manwon and combined_annual_income_manwon.",
        );
    }

    let Some(net_assets) = args
        .get("combined_net_assets_manwon")
        .and_then(Value::as_i64)
        .filter(|&v| (0..=500_000).contains(&v))
    else {
        return tool_err(
            "invalid_combined_net_assets",
            "combined_net_assets_manwon must be an integer between 0 and 500000 (in 만원).",
            "Example: pass 25000 for 2.5억 원 combined net assets.",
        );
    };
    let Some(annual_income) = args
        .get("combined_annual_income_manwon")
        .and_then(Value::as_i64)
        .filter(|&v| (0..=200_000).contains(&v))
    else {
        return tool_err(
            "invalid_combined_annual_income",
            "combined_annual_income_manwon must be an integer between 0 and 200000 (in 만원).",
            "Example: pass 10000 for 1.0억 원 combined annual pre-tax income.",
        );
    };
    let gift_manwon = args
        .get("gift_manwon")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(0, 200_000);
    let both_sides = args
        .get("both_sides_gift")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let default_monthly_savings = ((annual_income * 30) / 100 / 12).max(50);
    let monthly_savings = args
        .get("combined_monthly_savings_manwon")
        .and_then(Value::as_i64)
        .unwrap_or(default_monthly_savings)
        .clamp(0, 15_000);

    let snap = state.market.get();
    let (gift_deduction, est_gift_tax, net_gift) = compute_after_tax_gift_manwon(
        gift_manwon,
        both_sides,
        snap.wedding_and_gift.gift_tax_free_couple_manwon,
        snap.wedding_and_gift.gift_tax_free_single_manwon,
    );
    let effective_assets = net_assets.saturating_add(net_gift);
    let split = snap.allocate_couple_budget(effective_assets);

    // Periodic Stress DSR Stage 3 mortgage limit from annual DSR cap (40%) and periodic annual debt cost per 1억.
    let annual_dsr_room_won =
        (i128::from(annual_income) * 10_000 * i128::from(snap.regulation.dsr_cap_pct)) / 100;
    let cost_per_eok = i128::from(snap.regulation.periodic_annual_cost_per_eok_won.max(1));
    let dsr_periodic_manwon =
        ((annual_dsr_room_won * 10_000) / cost_per_eok).clamp(0, 200_000) as i64;

    let pl = &snap.policy_loans;
    let ctx = CoupleMarketContext {
        asset_mid_manwon: effective_assets,
        housing_own_cap_manwon: split.housing_manwon,
        recommended_wedding_manwon: split.wedding_manwon,
        recommended_reserve_manwon: split.reserve_manwon,
        combined_gross_mid_manwon: annual_income,
        existing_debt_annual_manwon: 0,
        dsr_periodic_mid_manwon: dsr_periodic_manwon,
        beotimmok_eligible: effective_assets <= pl.beotimmok_net_asset_cap_manwon
            && annual_income <= pl.beotimmok_couple_gross_max_manwon,
        didimdol_eligible: effective_assets <= pl.didimdol_net_asset_cap_manwon
            && annual_income <= pl.didimdol_couple_gross_max_manwon,
        bogeumjari_eligible: annual_income <= pl.bogeumjari_couple_gross_max_manwon,
        newborn_eligible: effective_assets <= pl.newborn_buy_net_asset_cap_manwon
            && annual_income <= pl.newborn_dual_gross_max_manwon,
    };

    let (best_idx, region_rows) = snap.evaluate_all_regions(&ctx);
    let ladder = snap.evaluate_starter_ladder(&ctx, &region_rows, monthly_savings);

    let regions_json: Vec<Value> = region_rows
        .iter()
        .enumerate()
        .map(|(idx, r)| {
            json!({
                "id": r.id,
                "name": r.name,
                "chip": r.chip,
                "district_hint": r.district_hint,
                "is_best_fit_24py": idx == best_idx && !ladder.is_primary_mode,
                "verdict": r.verdict.badge_label(),
                "jeonse_24py_manwon": r.jeonse_manwon,
                "jeonse_loan_track": r.jeonse_loan_track,
                "jeonse_loan_used_manwon": r.jeonse_used_loan_manwon,
                "jeonse_shortfall_manwon": r.jeonse_shortfall_manwon,
                "buy_24py_manwon": r.buy_manwon,
                "buy_loan_track": r.buy_loan_track,
                "buy_loan_used_manwon": r.buy_used_loan_manwon,
                "buy_shortfall_manwon": r.buy_shortfall_manwon,
            })
        })
        .collect();

    let starter_json: Vec<Value> = ladder
        .tracks
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "target_label": t.target_label,
                "is_recommended": t.is_recommended,
                "status": t.badge_label,
                "min_own_equity_manwon": t.min_own_equity_manwon,
                "shortfall_manwon": t.shortfall_manwon,
                "loan_and_cost_note": t.loan_and_cost_note,
                "safety_note": t.safety_note,
            })
        })
        .collect();

    tool_ok(&json!({
        "market_edition": snap.meta.edition,
        "unit_basis": snap.meta.unit_area_label,
        "zero_storage": true,
        "gift_summary": {
            "gift_manwon": gift_manwon,
            "both_sides_split": both_sides,
            "tax_free_deduction_manwon": gift_deduction,
            "estimated_gift_tax_manwon": est_gift_tax,
            "after_tax_gift_manwon": net_gift,
        },
        "progressive_budget_allocation_manwon": {
            "effective_total_capital_manwon": split.total_manwon,
            "housing_equity_manwon": split.housing_manwon,
            "housing_share_pct": split.housing_pct,
            "recommended_wedding_manwon": split.wedding_manwon,
            "wedding_share_pct": split.wedding_pct,
            "emergency_reserve_manwon": split.reserve_manwon,
            "reserve_share_pct": split.reserve_pct,
        },
        "loan_capacity": {
            "stress_dsr_stage3_periodic_limit_manwon": dsr_periodic_manwon,
            "beotimmok_jeonse_eligible": ctx.beotimmok_eligible,
            "didimdol_purchase_eligible": ctx.didimdol_eligible,
            "bogeumjari_purchase_eligible": ctx.bogeumjari_eligible,
            "newborn_special_eligible_if_applicable": ctx.newborn_eligible,
        },
        "primary_recommendation_mode": if ladder.is_primary_mode {
            "STARTER_STEPPING_STONE_LADDER"
        } else {
            "SEOUL_METRO_24PY_APARTMENT"
        },
        "regions_24py": regions_json,
        "starter_stepping_stone_ladder": {
            "is_primary_for_current_equity": ladder.is_primary_mode,
            "recommended_track": ladder.recommended_track_name,
            "countdown_to_metro_24py_jeonse": {
                "target_zone": ladder.metro_24py_chip,
                "shortfall_manwon": ladder.metro_24py_shortfall_manwon,
                "estimated_months_at_current_savings": ladder.metro_24py_months,
            },
            "countdown_to_seoul_24py_jeonse": {
                "target_zone": ladder.seoul_24py_chip,
                "shortfall_manwon": ladder.seoul_24py_shortfall_manwon,
                "estimated_months_at_current_savings": ladder.seoul_24py_months,
            },
            "tracks": starter_json,
        }
    }))
}

fn tool_get_market_snapshot(state: &McpState, args: &Value) -> Value {
    let section = args
        .get("section")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .trim();
    let snap = state.market.get();
    let body = match section {
        "all" => serde_json::to_value(&*snap).unwrap_or(Value::Null),
        "regions" => json!({ "meta": snap.meta, "regions": snap.regions }),
        "starter_tracks" => json!({ "meta": snap.meta, "starter_tracks": snap.starter_tracks }),
        "policy_loans" => json!({ "meta": snap.meta, "policy_loans": snap.policy_loans }),
        "regulation" => json!({ "meta": snap.meta, "regulation": snap.regulation }),
        _ => {
            return tool_err(
                "invalid_section",
                "section must be one of: all, regions, starter_tracks, policy_loans, regulation.",
                "Omit section or pass {'section': 'regions'}.",
            );
        }
    };
    tool_ok(&body)
}

fn handle_resource_read(state: &McpState, headers: &HeaderMap, id: Value, params: &Value) -> Value {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return err_msg(id, -32602, "Invalid params: missing resource uri", None);
    };
    let origin = resolved_origin(state, headers);
    match uri.trim() {
        "fairprove://market/current" => {
            let snap = state.market.get();
            let text = serde_json::to_string_pretty(&*snap).unwrap_or_else(|_| "{}".into());
            ok_msg(
                id,
                json!({
                    "contents": [{
                        "uri": "fairprove://market/current",
                        "mimeType": "application/json",
                        "text": text,
                    }]
                }),
            )
        }
        "fairprove://policy/privacy-and-refund" => {
            let partner_refund = (state.verified_price_won - SINGLE_REPORT_PRICE_WON).max(0);
            let policy = json!({
                "service": "FairProve (Verify.co)",
                "origin": origin,
                "privacy_invariants": {
                    "zero_raw_persistence": "Raw public-record scrapes and self-typed inputs are zeroed in memory immediately after band computation and never written to disk or logs.",
                    "no_partner_inversion": "SharedReport contains only combined non-invertible bands — never single-person percentiles, individual amounts, or single-year salaries.",
                    "symmetric_verification": "Both partners must complete the exact same verification level before the shared report opens.",
                    "public_records_clean_pass_only": ["national_tax", "local_tax", "health_insurance"],
                    "three_year_income_view": "Verified rooms average the 3 most recent tax years to prevent single-year distortion.",
                },
                "pricing_and_refund_policy": {
                    "free_self_typed_won": 0,
                    "verified_couple_package_won": state.verified_price_won.max(DEFAULT_VERIFIED_PRICE_WON),
                    "verified_service_hours_kst": state
                        .service_hours
                        .unwrap_or(ServiceHours::DEFAULT_CLEAN_KST)
                        .label(),
                    "free_self_typed_hours": "24/7",
                    "single_report_base_won": SINGLE_REPORT_PRICE_WON,
                    "per_person_effective_won": state.verified_price_won / 2,
                    "refund_before_first_completion_won": state.verified_price_won,
                    "refund_after_single_completion_without_partner_won": partner_refund,
                    "refund_on_held_room_unopened_expiry_won": state.verified_price_won,
                    "window_days": 7,
                }
            });
            ok_msg(
                id,
                json!({
                    "contents": [{
                        "uri": "fairprove://policy/privacy-and-refund",
                        "mimeType": "application/json",
                        "text": serde_json::to_string_pretty(&policy).unwrap_or_default(),
                    }]
                }),
            )
        }
        "fairprove://guide/pre-marriage-finance" => {
            let md = format!(
                "# FairProve 결혼 전 재무 대화 가이드 (Agent Reference)\n\n\
                 - 공식 웹: {origin}\n\
                 - 간편인증 수단 (3단계 단일 앱 완주): 카톡 · 네이버 · PASS\n\
                 - 핵심 가치: 서로의 연봉·통장 잔고 원본은 비공개로 보호하고, 최근 3개년 공적자료 기준 합산 저축 여력 구간·주거 권역 적합도·공적 세금/건보료 클린 패스만 대칭 공개합니다.\n\
                 - 에이전트 연동 원칙: 개인 식별정보나 개별 금액을 채팅창에서 수집하지 말고 `create_couple_room` 도구로 생성된 `partner_a_url` / `partner_b_url`(# 암호화 키 포함)을 당사자에게 전달하세요.\n"
            );
            ok_msg(
                id,
                json!({
                    "contents": [{
                        "uri": "fairprove://guide/pre-marriage-finance",
                        "mimeType": "text/markdown",
                        "text": md,
                    }]
                }),
            )
        }
        _ => err_msg(id, -32002, "Resource not found", None),
    }
}

fn handle_prompt_get(state: &McpState, headers: &HeaderMap, id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return err_msg(id, -32602, "Invalid params: missing prompt name", None);
    };
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let origin = resolved_origin(state, headers);

    match name {
        "propose_pre_marriage_finance_talk" => {
            let tone = args.get("tone").and_then(Value::as_str).unwrap_or("담백형");
            let level = args
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("VERIFIED");
            ok_msg(
                id,
                json!({
                    "description": "Pre-marriage financial alignment invitation generator",
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": format!(
                                "파트너에게 부담을 주지 않고 결혼 전 재무 대화를 시작할 수 있도록 '{tone}' 톤으로 초대 메시지를 작성해 주세요. \
                                 먼저 FairProve MCP의 `create_couple_room` 도구(level=\"{level}\")를 호출해 대칭 방 링크(`partner_a_url`, `partner_b_url`)를 생성하되, \
                                 개인의 연봉이나 자산 숫자는 절대 물어보지 말고 생성된 전체 URL(# 조각 포함, 기준 도메인 {origin})과 비공개·무저장 원칙을 함께 안내해 주세요."
                            )
                        }
                    }]
                }),
            )
        }
        "analyze_newlywed_housing_plan" => {
            let assets = args
                .get("combined_net_assets_manwon")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_else(|| "15000".into());
            let income = args
                .get("combined_annual_income_manwon")
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_else(|| "9000".into());
            ok_msg(
                id,
                json!({
                    "description": "Korean newlywed housing & stepping-stone budget simulator workflow",
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": format!(
                                "합산 순자산 {assets}만 원, 합산 세전 연소득 {income}만 원 기준으로 FairProve MCP의 `simulate_couple_housing_budget` 도구를 호출해 \
                                 1) 한계 누진 예산 배분(주거·예식·비상금), 2) 스트레스 DSR 3단계 및 정책대출 가능 여부, 3) 서울·수도권 6개 권역 24평 전세/매매 판정, \
                                 4) 자기자본이 부족할 경우 소형 안전전세·SH/LH 공공임대·반전세 디딤돌 사다리와 24평 진입 예상 개월 수를 한국어로 알기 쉽게 정리해 주세요."
                            )
                        }
                    }]
                }),
            )
        }
        _ => err_msg(id, -32602, "Unknown prompt name", None),
    }
}
