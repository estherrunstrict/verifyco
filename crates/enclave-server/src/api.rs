use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use askama::Template;
use enclave::{
    Answers, AttestationNonce, AuthMethod, AuthPoll, CheckKind, CodefProvider, CombineError,
    DisclosureChoice, Disclosures, FakeProvider, Identity, KeyRing, Partner, PartnerToken,
    ProviderError, ReportToken, RoomId, Secret, SessionError, SessionId, SessionPhase, SessionSpec,
    SessionStore, TokenError, UnixSeconds, VerifiedLevel, combine, parse_statement_in_memory,
    refresh,
};
use engine::{AllowanceToParents, NetAssets, OtherTransfers, PercentileTable, RentByTransfer};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::dev;

const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_STATEMENT_BODY_BYTES: usize = 4 * 1024 * 1024;
const INTERNAL_TOKEN_HEADER: &str = "x-enclave-token";
const AUTH_LIMIT_PER_IP: usize = 15;
const STATEMENT_LIMIT_PER_IP: usize = 20;
const ENCLAVE_RATE_WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_RATE_IP_ENTRIES: usize = 16_384;
const PERMISSIONS_POLICY: &str = "camera=(), microphone=(), geolocation=(), payment=(self)";

struct SlidingWindow {
    max: usize,
    window: Duration,
    entries: HashMap<IpAddr, VecDeque<Instant>>,
}

impl SlidingWindow {
    fn new(max: usize, window: Duration) -> Self {
        Self {
            max,
            window,
            entries: HashMap::new(),
        }
    }

    fn check(&mut self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        if let Some(q) = self.entries.get_mut(&ip) {
            while let Some(&front) = q.front() {
                if now.saturating_duration_since(front) >= self.window {
                    q.pop_front();
                } else {
                    break;
                }
            }
            if q.len() >= self.max {
                let oldest = q.front().copied().unwrap_or(now);
                let left = self
                    .window
                    .saturating_sub(now.saturating_duration_since(oldest));
                return Err(left.as_secs().max(1));
            }
            q.push_back(now);
            return Ok(());
        }
        if self.entries.len() >= MAX_RATE_IP_ENTRIES {
            let window = self.window;
            self.entries.retain(|_, q| {
                while let Some(&front) = q.front() {
                    if now.saturating_duration_since(front) >= window {
                        q.pop_front();
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
            if self.entries.len() >= MAX_RATE_IP_ENTRIES
                && let Some((&victim, _)) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied().unwrap_or(now))
            {
                let v = victim;
                self.entries.remove(&v);
            }
        }
        let mut q = VecDeque::with_capacity(1);
        q.push_back(now);
        self.entries.insert(ip, q);
        Ok(())
    }
}

pub struct EnclaveRateLimiter {
    auth: Mutex<SlidingWindow>,
    statement: Mutex<SlidingWindow>,
}

impl EnclaveRateLimiter {
    pub fn new() -> Self {
        Self {
            auth: Mutex::new(SlidingWindow::new(AUTH_LIMIT_PER_IP, ENCLAVE_RATE_WINDOW)),
            statement: Mutex::new(SlidingWindow::new(
                STATEMENT_LIMIT_PER_IP,
                ENCLAVE_RATE_WINDOW,
            )),
        }
    }

    fn check_auth(&self, ip: IpAddr) -> Result<(), u64> {
        self.auth
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .check(ip, Instant::now())
    }

    fn check_statement(&self, ip: IpAddr) -> Result<(), u64> {
        self.statement
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .check(ip, Instant::now())
    }
}

impl Default for EnclaveRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_client_ip(headers: &hyper::HeaderMap) -> IpAddr {
    for hop in headers
        .get_all("x-forwarded-for")
        .iter()
        .rev()
        .flat_map(|v| v.as_bytes().split(|&b| b == b',').rev())
        .map(<[u8]>::trim_ascii)
        .filter(|s| !s.is_empty())
    {
        if let Ok(s) = std::str::from_utf8(hop)
            && let Ok(ip) = s.parse::<IpAddr>()
        {
            return ip;
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

fn internal_authorized(state: &EnclaveState, headers: &hyper::HeaderMap) -> bool {
    if let Some(expected) = state.internal_token.as_deref() {
        let Some(provided) = headers
            .get(INTERNAL_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        else {
            return false;
        };
        return constant_time_eq(provided.as_bytes(), expected.as_bytes());
    }
    !headers.contains_key("x-forwarded-for")
}

fn browser_origin_allowed(state: &EnclaveState, headers: &hyper::HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(first) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let candidate = raw.trim().trim_end_matches('/');
    if candidate.eq_ignore_ascii_case("null") {
        let mut sfs = headers.get_all("sec-fetch-site").iter();
        let Some(site) = sfs.next() else {
            return false;
        };
        return sfs.next().is_none()
            && site
                .to_str()
                .ok()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("same-origin"));
    }
    if let Some(expected) = state.enclave_origin.as_deref() {
        return candidate.eq_ignore_ascii_case(expected.trim_end_matches('/'));
    }
    let Some((scheme, authority)) = candidate.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if !is_loopback_authority(authority) {
        return false;
    }
    match headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        Some(host) => is_loopback_authority(host) && authority.eq_ignore_ascii_case(host),
        None => true,
    }
}

fn rate_limited_reply(retry_after_secs: u64) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::RETRY_AFTER, retry_after_secs.max(1).to_string())
        .body(Full::new(Bytes::from_static(
            br#"{"error":"rate_limited"}"#,
        )))
        .expect("valid 429 reply")
}
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_WEB_SESSIONS: usize = 4_096;
const WEB_META_GRACE_SECS: i64 = 3_600;
const DEFAULT_APPROVALS_PER_PERSON: u8 = 2;

const HTML_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; \
    img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'";

const HSTS: &str = "max-age=31536000; includeSubDomains";

fn encode_check(kind: CheckKind) -> u8 {
    match kind {
        CheckKind::NationalTax => 1,
        CheckKind::LocalTax => 2,
        CheckKind::HealthInsurance => 3,
    }
}

fn decode_check(code: u8) -> Option<CheckKind> {
    match code {
        1 => Some(CheckKind::NationalTax),
        2 => Some(CheckKind::LocalTax),
        3 => Some(CheckKind::HealthInsurance),
        _ => None,
    }
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct WebMeta {
    return_url: Option<String>,
    approvals_per_person: u8,
    handle: Option<String>,
    failed_checks: Vec<u8>,
    #[zeroize(skip)]
    expires_at: UnixSeconds,
}

struct WebPageMeta {
    approvals_per_person: u8,
    handle: Option<String>,
    failed_checks: Vec<CheckKind>,
}

#[derive(Default)]
pub struct WebSessions {
    entries: Mutex<HashMap<SessionId, WebMeta>>,
}

impl WebSessions {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert(&self, id: SessionId, meta: WebMeta, now: UnixSeconds) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() >= MAX_WEB_SESSIONS {
            guard.retain(|_, existing| now < existing.expires_at);
            if guard.len() >= MAX_WEB_SESSIONS
                && let Some(oldest) = guard
                    .iter()
                    .min_by_key(|(_, existing)| existing.expires_at)
                    .map(|(key, _)| key.clone())
            {
                guard.remove(&oldest);
            }
        }
        guard.insert(id, meta);
    }

    fn page_meta(&self, id: &SessionId) -> Option<WebPageMeta> {
        let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(id).map(|meta| WebPageMeta {
            approvals_per_person: meta.approvals_per_person,
            handle: meta.handle.clone(),
            failed_checks: meta
                .failed_checks
                .iter()
                .filter_map(|&code| decode_check(code))
                .collect(),
        })
    }

    fn set_handle(&self, id: &SessionId, handle: String) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(meta) = guard.get_mut(id) {
            meta.handle = Some(handle);
        }
    }

    fn set_failed_checks(&self, id: &SessionId, failed_checks: &[CheckKind]) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(meta) = guard.get_mut(id) {
            meta.failed_checks = failed_checks.iter().copied().map(encode_check).collect();
        }
    }

    fn get_return_url(&self, id: &SessionId) -> Option<String> {
        let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(id).and_then(|m| m.return_url.clone())
    }

    fn take_return_url(&self, id: &SessionId) -> Option<String> {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.remove(id).and_then(|m| m.return_url.clone())
    }

    pub fn evict_expired(&self, now: UnixSeconds) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.retain(|_, meta| now < meta.expires_at);
    }
}

pub struct EnclaveState {
    pub keys: Arc<KeyRing>,
    pub table: Arc<PercentileTable>,
    pub sessions: Arc<SessionStore>,
    pub web_sessions: Arc<WebSessions>,
    pub report_ttl_secs: i64,
    pub dev_fake: Option<Arc<FakeProvider>>,
    pub codef: Option<Arc<CodefProvider>>,
    pub app_origin: Option<String>,
    pub enclave_origin: Option<String>,
    pub internal_token: Option<Zeroizing<String>>,
    pub rate_limiter: Arc<EnclaveRateLimiter>,
}

#[derive(Template)]
#[template(path = "identity.html")]
struct IdentityPage {
    session_id: String,
}

#[derive(Template)]
#[template(path = "approve.html")]
struct ApprovePage {
    session_id: String,
    approvals_per_person: u8,
    fake_approve_path: Option<String>,
    fact_only: bool,
}

#[derive(Template)]
#[template(path = "questions.html")]
struct QuestionsPage {
    session_id: String,
    checks_json: String,
    ready: bool,
    fact_only: bool,
}

#[derive(Template)]
#[template(path = "notice.html")]
struct NoticePage {
    session_id: String,
    failed_checks: Vec<&'static str>,
}

#[derive(Serialize)]
struct CheckItem {
    code: &'static str,
    label: &'static str,
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSessionRequest {
    room_id: RoomId,
    partner: Partner,
    level: VerifiedLevel,
    room_expires_at: UnixSeconds,
    #[serde(default)]
    room_anchor_at: Option<UnixSeconds>,
    #[serde(default)]
    return_url: Option<String>,
    #[serde(default)]
    approvals_per_person: Option<u8>,
}

#[derive(Serialize)]
struct SessionCreatedBody {
    session_id: SessionId,
    expires_at: UnixSeconds,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRequest {
    identity: Identity,
    method: AuthMethod,
}

#[derive(Serialize)]
struct AuthResponse {
    handle: String,
}

#[derive(Serialize)]
struct ProgressInfo {
    step: u8,
    total: u8,
    label: &'static str,
    checking: bool,
    retry_count: u8,
}

#[derive(Serialize)]
struct StatusResponse {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<ProgressInfo>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswersRequest {
    allowance_to_parents: AllowanceToParents,
    rent_by_transfer: RentByTransfer,
    other_transfers: OtherTransfers,
    net_assets: NetAssets,
    #[serde(default)]
    spending_monthly: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisclosureRequest {
    choice: DisclosureChoice,
}

#[derive(Serialize)]
struct TokenResponse {
    partner_token: PartnerToken,
    header: enclave::PartnerHeader,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CombineRequest {
    token_a: PartnerToken,
    token_b: PartnerToken,
    #[serde(default)]
    disclosures: Disclosures,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshRequest {
    report_token: ReportToken,
}

#[derive(Serialize)]
struct RefreshResponse {
    report_token: ReportToken,
}

const fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    hash
}

const AUTH_JS_BYTES: &[u8] = include_bytes!("../static/auth.js");
const AUTH_CSS_BYTES: &[u8] = include_bytes!("../static/auth.css");
pub const AUTH_JS_HASH: u64 = fnv1a64(AUTH_JS_BYTES);
pub const AUTH_CSS_HASH: u64 = fnv1a64(AUTH_CSS_BYTES);

pub async fn route(
    state: Arc<EnclaveState>,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let hsts = state
        .app_origin
        .as_deref()
        .is_some_and(|origin| origin.starts_with("https://"));
    let response = dispatch(state, req).await;
    Ok(with_security_headers(response, hsts))
}

async fn dispatch(state: Arc<EnclaveState>, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let (parts, body) = req.into_parts();
    let method = &parts.method;
    let path = parts.uri.path();
    let query = parts.uri.query();
    let headers = &parts.headers;

    if *method == Method::GET && path == "/v1/health" {
        return json_static(StatusCode::OK, r#"{"status":"ok"}"#);
    }

    if *method == Method::GET && path == "/static/auth.js" {
        return static_asset_cached(
            headers,
            query,
            AUTH_JS_BYTES,
            AUTH_JS_HASH,
            "text/javascript; charset=utf-8",
            "no-cache",
        );
    }

    if *method == Method::GET && path == "/static/auth.css" {
        return static_asset_cached(
            headers,
            query,
            AUTH_CSS_BYTES,
            AUTH_CSS_HASH,
            "text/css; charset=utf-8",
            "no-cache",
        );
    }

    if *method == Method::GET && path == "/static/fairprove-logo.jpg" {
        let bytes = include_bytes!("../../app/static/fairprove-logo.jpg");
        return static_asset_cached(
            headers,
            query,
            bytes,
            fnv1a64(bytes),
            "image/jpeg",
            "public, max-age=604800",
        );
    }

    if *method == Method::GET && path == "/static/push-chime.wav" {
        let bytes = include_bytes!("../../app/static/push-chime.wav");
        return static_asset_cached(
            headers,
            query,
            bytes,
            fnv1a64(bytes),
            "audio/wav",
            "public, max-age=604800",
        );
    }

    if *method == Method::GET
        && let Some(icon_bytes) = match path {
            "/static/icon-wipe.png" => Some(&include_bytes!("../../app/static/icon-wipe.png")[..]),
            "/static/icon-lock.png" => Some(&include_bytes!("../../app/static/icon-lock.png")[..]),
            "/static/icon-pair.png" => Some(&include_bytes!("../../app/static/icon-pair.png")[..]),
            "/static/icon-shield.png" => {
                Some(&include_bytes!("../../app/static/icon-shield.png")[..])
            }
            "/static/icon-phone.png" => {
                Some(&include_bytes!("../../app/static/icon-phone.png")[..])
            }
            "/static/icon-scan.png" => Some(&include_bytes!("../../app/static/icon-scan.png")[..]),
            "/static/icon-doc.png" => Some(&include_bytes!("../../app/static/icon-doc.png")[..]),
            "/static/icon-card.png" => Some(&include_bytes!("../../app/static/icon-card.png")[..]),
            "/static/icon-home.png" => Some(&include_bytes!("../../app/static/icon-home.png")[..]),
            "/static/icon-chart.png" => {
                Some(&include_bytes!("../../app/static/icon-chart.png")[..])
            }
            "/static/icon-chat.png" => Some(&include_bytes!("../../app/static/icon-chat.png")[..]),
            "/static/icon-spark.png" => {
                Some(&include_bytes!("../../app/static/icon-spark.png")[..])
            }
            _ => None,
        }
    {
        return static_asset_cached(
            headers,
            query,
            icon_bytes,
            fnv1a64(icon_bytes),
            "image/png",
            "public, max-age=604800",
        );
    }

    if *method == Method::GET && path == "/v1/attestation" {
        if !internal_authorized(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden");
        }
        let Some(nonce_hex) = query.and_then(|q| query_param(q, "nonce")) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_nonce");
        };
        let Some(nonce) = AttestationNonce::parse_hex(nonce_hex) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_nonce");
        };
        let doc = state.keys.active().attest_local(&nonce, UnixSeconds::now());
        return json_reply(StatusCode::OK, &doc);
    }

    if *method == Method::GET
        && let Some(rest) = path.strip_prefix("/s/")
    {
        return handle_page(&state, rest);
    }

    if *method == Method::GET
        && let Some(rest) = path.strip_prefix("/v1/sessions/")
    {
        if let Some(id_hex) = rest.strip_suffix("/status") {
            let Some(sid) = SessionId::parse_hex(id_hex) else {
                return error_reply(StatusCode::NOT_FOUND, "session_not_found");
            };
            return match state.sessions.poll_auth(&sid) {
                Ok(AuthPoll::Pending) => {
                    let handle = state.web_sessions.page_meta(&sid).and_then(|m| m.handle);
                    let progress = state
                        .codef
                        .as_ref()
                        .and_then(|c| {
                            handle
                                .as_deref()
                                .and_then(|h| c.step_progress_for(h))
                                .or_else(|| c.current_step_progress())
                        })
                        .map(|p| ProgressInfo {
                            step: p.step,
                            total: p.total,
                            label: p.label,
                            checking: p.checking,
                            retry_count: p.retry_count,
                        });
                    json_reply(
                        StatusCode::OK,
                        &StatusResponse {
                            state: "pending",
                            reason: None,
                            return_url: None,
                            progress,
                        },
                    )
                }
                Ok(AuthPoll::Approved) => json_reply(
                    StatusCode::OK,
                    &StatusResponse {
                        state: "approved",
                        reason: None,
                        return_url: None,
                        progress: None,
                    },
                ),
                Err(err) => {
                    let return_url = is_terminal_error(err)
                        .then(|| state.web_sessions.get_return_url(&sid))
                        .flatten();
                    json_reply(
                        StatusCode::OK,
                        &StatusResponse {
                            state: "failed",
                            reason: Some(session_error_reason(err)),
                            return_url,
                            progress: None,
                        },
                    )
                }
            };
        }

        if let Some(id_hex) = rest.strip_suffix("/prefill") {
            let Some(sid) = SessionId::parse_hex(id_hex) else {
                return error_reply(StatusCode::NOT_FOUND, "session_not_found");
            };
            return match state.sessions.prefill(&sid) {
                Ok(Some(prefill)) => json_reply(StatusCode::OK, &prefill),
                Ok(None) => json_static(StatusCode::OK, "{}"),
                Err(err) => {
                    let return_url = is_terminal_error(err)
                        .then(|| state.web_sessions.get_return_url(&sid))
                        .flatten();
                    session_error_reply(err, return_url)
                }
            };
        }

        if let Some(id_hex) = rest.strip_suffix("/preview") {
            let Some(sid) = SessionId::parse_hex(id_hex) else {
                return error_reply(StatusCode::NOT_FOUND, "session_not_found");
            };
            return match state.sessions.preview(&sid) {
                Ok(preview) => json_reply(StatusCode::OK, &preview),
                Err(err) => {
                    let return_url = is_terminal_error(err)
                        .then(|| state.web_sessions.get_return_url(&sid))
                        .flatten();
                    session_error_reply(err, return_url)
                }
            };
        }
    }

    if let Some(rest) = path.strip_prefix("/dev/") {
        let Some(fake) = state.dev_fake.as_deref() else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        let Some((action, handle)) = rest.split_once('/') else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        if handle.contains('/') {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        }
        let body = match read_body(body).await {
            Ok(b) => b,
            Err(resp) => return resp,
        };
        return dev::handle(fake, method, action, handle, query, headers, &body);
    }

    if *method != Method::POST {
        return error_reply(StatusCode::NOT_FOUND, "not_found");
    }

    if let Some(rest) = path.strip_prefix("/v1/sessions/")
        && let Some(id_hex) = rest.strip_suffix("/statement")
        && !id_hex.contains('/')
    {
        if !browser_origin_allowed(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden_origin");
        }
        if let Err(retry_secs) = state
            .rate_limiter
            .check_statement(extract_client_ip(headers))
        {
            return rate_limited_reply(retry_secs);
        }
        let Some(sid) = SessionId::parse_hex(id_hex) else {
            return error_reply(StatusCode::NOT_FOUND, "session_not_found");
        };
        if let Err(err) = state.sessions.inspect(&sid) {
            let return_url = is_terminal_error(err)
                .then(|| state.web_sessions.get_return_url(&sid))
                .flatten();
            return session_error_reply(err, return_url);
        }
        let raw_buf = match read_body_with_limit(body, MAX_STATEMENT_BODY_BYTES).await {
            Ok(b) => b,
            Err(resp) => return resp,
        };
        return match parse_statement_in_memory(raw_buf) {
            Ok(summary) => json_reply(StatusCode::OK, &summary),
            Err(err) => error_reply(StatusCode::UNPROCESSABLE_ENTITY, err.code()),
        };
    }

    let body = match read_body(body).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let now = UnixSeconds::now();

    if path == "/v1/sessions" {
        if !internal_authorized(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden");
        }
        let Ok(req) = serde_json::from_slice::<CreateSessionRequest>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        if let Some(ref url) = req.return_url
            && !validate_return_url(url, state.app_origin.as_deref(), state.dev_fake.is_some())
        {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        }
        let approvals_per_person = match req.approvals_per_person {
            None => DEFAULT_APPROVALS_PER_PERSON,
            Some(0) => return error_reply(StatusCode::BAD_REQUEST, "invalid_request"),
            Some(n) => n,
        };
        let spec = SessionSpec {
            room_id: req.room_id,
            partner: req.partner,
            level: req.level,
            room_expires_at: req.room_expires_at,
            room_anchor_at: req.room_anchor_at,
        };
        return match state.sessions.create(spec) {
            Ok((session_id, expires_at)) => {
                let retain_until = expires_at
                    .checked_add_secs(WEB_META_GRACE_SECS)
                    .unwrap_or(expires_at);
                state.web_sessions.insert(
                    session_id.clone(),
                    WebMeta {
                        return_url: req.return_url,
                        approvals_per_person,
                        handle: None,
                        failed_checks: Vec::new(),
                        expires_at: retain_until,
                    },
                    now,
                );
                json_reply(
                    StatusCode::CREATED,
                    &SessionCreatedBody {
                        session_id,
                        expires_at,
                    },
                )
            }
            Err(err) => session_error_reply(err, None),
        };
    }

    if path == "/v1/combine" {
        if !internal_authorized(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden");
        }
        let Ok(req) = serde_json::from_slice::<CombineRequest>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        return match combine(
            &state.keys,
            &state.table,
            &req.token_a,
            &req.token_b,
            req.disclosures,
            state.report_ttl_secs,
            now,
        ) {
            Ok(out) => json_reply(StatusCode::OK, &out),
            Err(err) => combine_error_reply(err),
        };
    }

    if path == "/v1/refresh" {
        if !internal_authorized(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden");
        }
        let Ok(req) = serde_json::from_slice::<RefreshRequest>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        return match refresh(&state.keys, &req.report_token, state.report_ttl_secs, now) {
            Ok(report_token) => json_reply(StatusCode::OK, &RefreshResponse { report_token }),
            Err(err) => combine_error_reply(err),
        };
    }

    if let Some(rest) = path.strip_prefix("/v1/sessions/") {
        if !browser_origin_allowed(&state, headers) {
            return error_reply(StatusCode::FORBIDDEN, "forbidden_origin");
        }
        let Some((id_hex, action)) = rest.split_once('/') else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        if action.contains('/') {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        }
        let Some(sid) = SessionId::parse_hex(id_hex) else {
            return error_reply(StatusCode::NOT_FOUND, "session_not_found");
        };
        return match action {
            "confirm" => {
                if let Some(codef) = state.codef.as_ref() {
                    let handle = state.web_sessions.page_meta(&sid).and_then(|m| m.handle);
                    codef.confirm_for(handle.as_deref());
                }
                json_reply(StatusCode::OK, &serde_json::json!({ "ok": true }))
            }
            "reset" => {
                if let Some(codef) = state.codef.as_ref() {
                    let handle = state.web_sessions.page_meta(&sid).and_then(|m| m.handle);
                    codef.cancel_for(handle.as_deref()).await;
                }
                match state.sessions.reset_auth(&sid) {
                    Ok(()) => json_reply(StatusCode::OK, &serde_json::json!({ "ok": true })),
                    Err(err) => {
                        let return_url = is_terminal_error(err)
                            .then(|| state.web_sessions.get_return_url(&sid))
                            .flatten();
                        session_error_reply(err, return_url)
                    }
                }
            }
            "auth" => {
                if let Err(retry_secs) = state.rate_limiter.check_auth(extract_client_ip(headers)) {
                    return rate_limited_reply(retry_secs);
                }
                let Ok(req) = serde_json::from_slice::<AuthRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                match state
                    .sessions
                    .start_auth(&sid, Secret::new(req.identity), req.method)
                    .await
                {
                    Ok(handle) => {
                        let handle_str = handle.to_string();
                        state.web_sessions.set_handle(&sid, handle_str.clone());
                        json_reply(StatusCode::OK, &AuthResponse { handle: handle_str })
                    }
                    Err(err) => {
                        let return_url = (!matches!(err, SessionError::Provider(_))
                            && is_terminal_error(err))
                        .then(|| state.web_sessions.get_return_url(&sid))
                        .flatten();
                        session_error_reply(err, return_url)
                    }
                }
            }
            "answers" => {
                let Ok(req) = serde_json::from_slice::<AnswersRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                let answers = Answers {
                    allowance_to_parents: req.allowance_to_parents,
                    rent_by_transfer: req.rent_by_transfer,
                    other_transfers: req.other_transfers,
                };
                match state.sessions.set_answers_with_spending(
                    &sid,
                    answers,
                    req.net_assets,
                    req.spending_monthly,
                ) {
                    Ok(()) => json_static(StatusCode::OK, r#"{"ok":true}"#),
                    Err(err) => {
                        let return_url = is_terminal_error(err)
                            .then(|| state.web_sessions.get_return_url(&sid))
                            .flatten();
                        session_error_reply(err, return_url)
                    }
                }
            }
            "finish" => {
                drop(body);
                match state.sessions.finish(&sid).await {
                    Ok(preview) => {
                        if preview.requires_disclosure {
                            state
                                .web_sessions
                                .set_failed_checks(&sid, &preview.private_result.failed_checks);
                        }
                        json_reply(StatusCode::OK, &preview)
                    }
                    Err(err) => {
                        let return_url = is_terminal_error(err)
                            .then(|| state.web_sessions.get_return_url(&sid))
                            .flatten();
                        session_error_reply(err, return_url)
                    }
                }
            }
            "disclosure" => {
                let Ok(req) = serde_json::from_slice::<DisclosureRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                match state.sessions.set_disclosure(&sid, req.choice) {
                    Ok(()) => json_static(StatusCode::OK, r#"{"ok":true}"#),
                    Err(err) => {
                        let return_url = is_terminal_error(err)
                            .then(|| state.web_sessions.get_return_url(&sid))
                            .flatten();
                        session_error_reply(err, return_url)
                    }
                }
            }
            "token" => match state.sessions.issue_token(&sid, state.keys.active()) {
                Ok((partner_token, header)) => {
                    let return_url = state.web_sessions.take_return_url(&sid);
                    json_reply(
                        StatusCode::OK,
                        &TokenResponse {
                            partner_token,
                            header,
                            return_url,
                        },
                    )
                }
                Err(err) => {
                    let return_url = is_terminal_error(err)
                        .then(|| state.web_sessions.get_return_url(&sid))
                        .flatten();
                    session_error_reply(err, return_url)
                }
            },
            _ => error_reply(StatusCode::NOT_FOUND, "not_found"),
        };
    }

    error_reply(StatusCode::NOT_FOUND, "not_found")
}

fn handle_page(state: &EnclaveState, rest: &str) -> Response<Full<Bytes>> {
    let (id_hex, sub) = match rest.split_once('/') {
        Some((id, sub)) if !sub.contains('/') => (id, Some(sub)),
        Some(_) => return session_ended_page(StatusCode::NOT_FOUND),
        None => (rest, None),
    };
    let Some(sid) = SessionId::parse_hex(id_hex) else {
        return session_ended_page(StatusCode::NOT_FOUND);
    };
    let snapshot = match state.sessions.inspect(&sid) {
        Ok(snap) => snap,
        Err(err @ (SessionError::Expired | SessionError::RoomExpired | SessionError::NotFound)) => {
            if let Some(url) = state.web_sessions.get_return_url(&sid) {
                let reason = if matches!(err, SessionError::NotFound) {
                    "session_expired"
                } else {
                    session_error_reason(err)
                };
                return redirect(&format!("{url}?e={reason}"));
            }
            let status = if matches!(err, SessionError::NotFound) {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::GONE
            };
            return session_ended_page(status);
        }
        Err(_) => return session_ended_page(StatusCode::NOT_FOUND),
    };
    let meta = state.web_sessions.page_meta(&sid);
    let sid_hex = sid.to_hex();
    let has_failed_checks = meta.as_ref().is_some_and(|m| !m.failed_checks.is_empty());

    match sub {
        None => match snapshot.phase {
            SessionPhase::Open => render_template(IdentityPage {
                session_id: sid_hex,
            }),
            SessionPhase::Authing | SessionPhase::Collecting { approved: false } => {
                redirect(&format!("/s/{sid_hex}/approve"))
            }
            SessionPhase::AwaitingDisclosure => redirect(&format!("/s/{sid_hex}/notice")),
            SessionPhase::ReadyToMint if has_failed_checks => {
                redirect(&format!("/s/{sid_hex}/notice"))
            }
            SessionPhase::Collecting { approved: true }
            | SessionPhase::Finishing
            | SessionPhase::ReadyToMint => redirect(&format!("/s/{sid_hex}/questions")),
        },
        Some("approve") => match snapshot.phase {
            SessionPhase::Open => redirect(&format!("/s/{sid_hex}")),
            SessionPhase::AwaitingDisclosure => redirect(&format!("/s/{sid_hex}/notice")),
            SessionPhase::ReadyToMint if has_failed_checks => {
                redirect(&format!("/s/{sid_hex}/notice"))
            }
            SessionPhase::Collecting { approved: true }
            | SessionPhase::Finishing
            | SessionPhase::ReadyToMint => redirect(&format!("/s/{sid_hex}/questions")),
            SessionPhase::Authing | SessionPhase::Collecting { approved: false } => {
                let approvals_per_person = meta
                    .as_ref()
                    .map_or(DEFAULT_APPROVALS_PER_PERSON, |m| m.approvals_per_person);
                let fake_approve_path = state.dev_fake.as_ref().and_then(|_| {
                    meta.as_ref()
                        .and_then(|m| m.handle.as_deref())
                        .map(|h| format!("/dev/approve/{h}?s={sid_hex}"))
                });
                let fact_only = state
                    .codef
                    .as_ref()
                    .is_some_and(|c| c.is_one_shot_hometax());
                render_template(ApprovePage {
                    session_id: sid_hex,
                    approvals_per_person,
                    fake_approve_path,
                    fact_only,
                })
            }
        },
        Some("questions") => match snapshot.phase {
            SessionPhase::Open => redirect(&format!("/s/{sid_hex}")),
            SessionPhase::Authing | SessionPhase::Collecting { approved: false } => {
                let fact_only = state
                    .codef
                    .as_ref()
                    .is_some_and(|c| c.is_one_shot_hometax());
                match state.sessions.poll_auth(&sid) {
                    Ok(AuthPoll::Approved) => {
                        render_questions(sid_hex, &snapshot.level, false, fact_only)
                    }
                    Ok(AuthPoll::Pending) => redirect(&format!("/s/{sid_hex}/approve")),
                    Err(err) => {
                        let return_url = is_terminal_error(err)
                            .then(|| state.web_sessions.get_return_url(&sid))
                            .flatten();
                        if let Some(url) = return_url {
                            return redirect(&format!("{url}?e={}", session_error_reason(err)));
                        }
                        session_ended_page(StatusCode::GONE)
                    }
                }
            }
            SessionPhase::AwaitingDisclosure => redirect(&format!("/s/{sid_hex}/notice")),
            SessionPhase::ReadyToMint if has_failed_checks => {
                redirect(&format!("/s/{sid_hex}/notice"))
            }
            SessionPhase::Collecting { approved: true } | SessionPhase::Finishing => {
                let fact_only = state
                    .codef
                    .as_ref()
                    .is_some_and(|c| c.is_one_shot_hometax());
                render_questions(sid_hex, &snapshot.level, false, fact_only)
            }
            SessionPhase::ReadyToMint => {
                let fact_only = state
                    .codef
                    .as_ref()
                    .is_some_and(|c| c.is_one_shot_hometax());
                render_questions(sid_hex, &snapshot.level, true, fact_only)
            }
        },
        Some("notice") => match snapshot.phase {
            SessionPhase::Open => redirect(&format!("/s/{sid_hex}")),
            SessionPhase::Authing | SessionPhase::Collecting { approved: false } => {
                redirect(&format!("/s/{sid_hex}/approve"))
            }
            SessionPhase::Collecting { approved: true } | SessionPhase::Finishing => {
                redirect(&format!("/s/{sid_hex}/questions"))
            }
            SessionPhase::AwaitingDisclosure | SessionPhase::ReadyToMint => {
                let failed_checks: Vec<&'static str> = meta
                    .as_ref()
                    .map(|m| m.failed_checks.iter().copied().map(check_label).collect())
                    .unwrap_or_default();
                if failed_checks.is_empty() {
                    redirect(&format!("/s/{sid_hex}/questions"))
                } else {
                    render_template(NoticePage {
                        session_id: sid_hex,
                        failed_checks,
                    })
                }
            }
        },
        Some(_) => session_ended_page(StatusCode::NOT_FOUND),
    }
}

fn render_questions(
    session_id: String,
    level: &VerifiedLevel,
    ready: bool,
    fact_only: bool,
) -> Response<Full<Bytes>> {
    let items: Vec<CheckItem> = CheckKind::ALL
        .into_iter()
        .filter(|k| level.checks.contains(k))
        .map(|k| CheckItem {
            code: check_code(k),
            label: check_label(k),
        })
        .collect();
    let checks_json = serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned());
    render_template(QuestionsPage {
        session_id,
        checks_json,
        ready,
        fact_only,
    })
}

fn check_code(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::NationalTax => "national_tax",
        CheckKind::LocalTax => "local_tax",
        CheckKind::HealthInsurance => "health_insurance",
    }
}

fn check_label(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::NationalTax => "국세 체납",
        CheckKind::LocalTax => "지방세 체납",
        CheckKind::HealthInsurance => "건강보험료 체납",
    }
}

pub(crate) fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| {
            b.is_ascii_control()
                || matches!(
                    b,
                    b' ' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'\\' | b'@'
                )
        })
    {
        return None;
    }
    let (scheme, authority) = if let Some(r) = trimmed.strip_prefix("http://") {
        ("http", r)
    } else {
        ("https", trimmed.strip_prefix("https://")?)
    };
    if authority.is_empty() || authority.contains('/') {
        return None;
    }
    Some(format!("{scheme}://{authority}"))
}

fn is_loopback_authority(authority: &str) -> bool {
    let (host, port) = if let Some(rest) = authority.strip_prefix("[::1]") {
        match rest {
            "" => ("[::1]", None),
            r => match r.strip_prefix(':') {
                Some(p) => ("[::1]", Some(p)),
                None => return false,
            },
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    let loopback_host =
        host == "127.0.0.1" || host == "[::1]" || host.eq_ignore_ascii_case("localhost");
    let valid_port = match port {
        None => true,
        Some(p) => {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|n| n > 0)
        }
    };
    loopback_host && valid_port
}

fn validate_return_url(raw: &str, allowed_origin: Option<&str>, dev_mode: bool) -> bool {
    if raw.bytes().any(|b| {
        b.is_ascii_control() || matches!(b, b' ' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'\\')
    }) {
        return false;
    }
    let (scheme, rest) = if let Some(r) = raw.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = raw.strip_prefix("https://") {
        ("https", r)
    } else {
        return false;
    };
    let Some((authority, path)) = rest.split_once('/') else {
        return false;
    };
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let origin_ok = match allowed_origin {
        Some(expected) => format!("{scheme}://{authority}") == expected,
        None if dev_mode => scheme == "http" && is_loopback_authority(authority),
        None => false,
    };
    if !origin_ok {
        return false;
    }
    let Some(mid) = path
        .strip_prefix("r/")
        .and_then(|p| p.strip_suffix("/return"))
    else {
        return false;
    };
    mid.len() == 64 && mid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn session_error_reason(err: SessionError) -> &'static str {
    match err {
        SessionError::Provider(ProviderError::Cancelled) => "cancelled",
        SessionError::Provider(ProviderError::TimedOut) => "timeout",
        SessionError::Provider(ProviderError::ServiceHours) => "service_hours",
        SessionError::Provider(ProviderError::NotFound) => "identity_mismatch",
        SessionError::Expired | SessionError::RoomExpired | SessionError::NotFound => {
            "session_expired"
        }
        _ => "provider_error",
    }
}

fn is_terminal_error(err: SessionError) -> bool {
    matches!(
        err,
        SessionError::NotFound
            | SessionError::Expired
            | SessionError::RoomExpired
            | SessionError::Provider(_)
            | SessionError::Convert(_)
            | SessionError::Coarse(_)
            | SessionError::MissingSegment
    )
}

fn render_template(page: impl Template) -> Response<Full<Bytes>> {
    match page.render() {
        Ok(html) => html_response(StatusCode::OK, html),
        Err(_) => error_reply(StatusCode::INTERNAL_SERVER_ERROR, "template_error"),
    }
}

fn session_ended_page(status: StatusCode) -> Response<Full<Bytes>> {
    html_response(
        status,
        r#"<!doctype html><html lang="ko"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"><meta name="referrer" content="no-referrer"><title>인증 세션 만료 · FairProve</title><link rel="icon" href="/static/fairprove-logo.jpg?v=2" type="image/jpeg"><link rel="stylesheet" href="/static/auth.css"></head><body data-page="ended"><div class="app"><main><header class="top"><span class="brand">fairprove</span><span class="top-pill"><img class="fp-emo fp-emo-xs" src="/static/icon-lock.png" alt="" width="20" height="20"> 만료</span></header><div class="content flow-screen flow-center"><div class="orb-stage"><div class="glass-orb" aria-hidden="true"><img class="fp-emo-orb" src="/static/icon-lock.png" alt="" width="92" height="92"></div><h1 class="flow-title center">인증 세션이 끝났어요</h1><p class="sub center">시간이 지났거나 이미 끝난 인증이에요. 방 화면으로 돌아가 다시 시작해 주세요.</p></div></div></main></div></body></html>"#.to_owned(),
    )
}

fn html_response(status: StatusCode, html: String) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Full::new(Bytes::from(html)))
        .expect("valid html response")
}

fn redirect(location: &str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, location)
        .body(Full::new(Bytes::new()))
        .expect("valid redirect")
}

fn static_asset_cached(
    headers: &hyper::HeaderMap,
    query: Option<&str>,
    bytes: &'static [u8],
    hash: u64,
    content_type: &'static str,
    default_cache: &'static str,
) -> Response<Full<Bytes>> {
    let etag = format!("\"{hash:016x}\"");
    let cache = if query
        .and_then(|q| query_param(q, "v"))
        .is_some_and(|v| v == hash.to_string().as_str())
    {
        "public, max-age=31536000, immutable"
    } else {
        default_cache
    };
    let matches_etag = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',')
                .any(|part| part.trim() == etag || part.trim() == "*")
        });
    if matches_etag {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, cache)
            .body(Full::new(Bytes::new()))
            .expect("valid 304 asset");
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache)
        .header(header::ETAG, etag)
        .body(Full::new(Bytes::from_static(bytes)))
        .expect("valid asset")
}

async fn read_body(body: Incoming) -> Result<Zeroizing<Vec<u8>>, Response<Full<Bytes>>> {
    read_body_with_limit(body, MAX_BODY_BYTES).await
}

async fn read_body_with_limit(
    body: Incoming,
    max_bytes: usize,
) -> Result<Zeroizing<Vec<u8>>, Response<Full<Bytes>>> {
    let mut limited = Limited::new(body, max_bytes);
    let mut buf = Zeroizing::new(Vec::new());
    let fut = async {
        while let Some(frame_res) = limited.frame().await {
            let frame = match frame_res {
                Ok(frame) => frame,
                Err(err) if err.is::<LengthLimitError>() => {
                    return Err(error_reply(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "payload_too_large",
                    ));
                }
                Err(_) => return Err(error_reply(StatusCode::BAD_REQUEST, "invalid_request")),
            };
            if let Some(data) = frame.data_ref() {
                if buf.len() + data.len() > max_bytes {
                    return Err(error_reply(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "payload_too_large",
                    ));
                }
                buf.extend_from_slice(data);
            }
        }
        Ok(())
    };
    match tokio::time::timeout(BODY_READ_TIMEOUT, fut).await {
        Ok(Ok(())) => Ok(buf),
        Ok(Err(resp)) => Err(resp),
        Err(_) => Err(error_reply(StatusCode::REQUEST_TIMEOUT, "request_timeout")),
    }
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn session_error_reply(err: SessionError, return_url: Option<String>) -> Response<Full<Bytes>> {
    let status = match err {
        SessionError::NotFound => StatusCode::NOT_FOUND,
        SessionError::Expired | SessionError::RoomExpired => StatusCode::GONE,
        SessionError::CapacityReached => StatusCode::SERVICE_UNAVAILABLE,
        SessionError::InvalidSpec => StatusCode::BAD_REQUEST,
        SessionError::AlreadyStarted
        | SessionError::AuthNotStarted
        | SessionError::AnswersRequired
        | SessionError::AlreadyFinished
        | SessionError::DisclosureRequired
        | SessionError::NotFlagged
        | SessionError::InvalidState => StatusCode::CONFLICT,
        SessionError::Provider(ProviderError::Cancelled) => StatusCode::CONFLICT,
        SessionError::Provider(ProviderError::TimedOut) => StatusCode::REQUEST_TIMEOUT,
        SessionError::Provider(ProviderError::NotFound) => StatusCode::NOT_FOUND,
        SessionError::Provider(ProviderError::ServiceHours | ProviderError::Unavailable) => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        SessionError::Provider(ProviderError::Malformed { .. }) => StatusCode::BAD_GATEWAY,
        SessionError::Convert(_) | SessionError::Coarse(_) | SessionError::MissingSegment => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        SessionError::Token(tok) => token_status(tok),
    };
    let reason = return_url.is_some().then(|| session_error_reason(err));
    let bytes = serde_json::to_vec(&ErrorBody {
        error: err.code(),
        reason,
        return_url,
    })
    .expect("error serializes");
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(bytes)))
        .expect("valid response")
}

fn combine_error_reply(err: CombineError) -> Response<Full<Bytes>> {
    let status = match err {
        CombineError::Token(tok) => token_status(tok),
        CombineError::InvalidTtl => StatusCode::BAD_REQUEST,
        CombineError::RoomMismatch
        | CombineError::SamePartner
        | CombineError::LevelMismatch
        | CombineError::NotFlagged
        | CombineError::HeldNotRefreshable => StatusCode::CONFLICT,
        CombineError::MissingSegment | CombineError::YearsSpan => StatusCode::UNPROCESSABLE_ENTITY,
    };
    error_reply(status, err.code())
}

fn token_status(err: TokenError) -> StatusCode {
    match err {
        TokenError::Malformed | TokenError::WrongKind => StatusCode::BAD_REQUEST,
        TokenError::UnknownKey | TokenError::InvalidSignature | TokenError::DecryptFailed => {
            StatusCode::UNAUTHORIZED
        }
        TokenError::Expired => StatusCode::GONE,
        TokenError::CheckMismatch => StatusCode::CONFLICT,
    }
}

fn json_static(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("valid response")
}

fn json_reply<T: Serialize>(status: StatusCode, value: &T) -> Response<Full<Bytes>> {
    match serde_json::to_vec(value) {
        Ok(bytes) => Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(bytes)))
            .expect("valid response"),
        Err(_) => error_reply(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    }
}

fn error_reply(status: StatusCode, code: &'static str) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(&ErrorBody {
        error: code,
        reason: None,
        return_url: None,
    })
    .expect("fixed error serializes");
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(bytes)))
        .expect("valid response")
}

fn with_security_headers(mut response: Response<Full<Bytes>>, hsts: bool) -> Response<Full<Bytes>> {
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(header::HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(HTML_CSP),
    );
    headers.insert(
        "permissions-policy",
        header::HeaderValue::from_static(PERMISSIONS_POLICY),
    );
    if hsts {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            header::HeaderValue::from_static(HSTS),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn enclave_templates_never_reference_another_origin_or_banned_words() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for origin in ["http://", "https://", "//"] {
                assert!(
                    !text.contains(origin),
                    "{} references another origin ({origin})",
                    path.display()
                );
            }
            for banned in [
                "검증",
                "자산 확인",
                "탈락",
                "연체",
                "카드론",
                "현금서비스",
                "국세",
                "지방세",
                "건강보험료",
                "체납",
            ] {
                assert!(
                    !text.contains(banned),
                    "{} contains forbidden or hardcoded term {banned}",
                    path.display()
                );
            }
            seen += 1;
        }
        assert_eq!(seen, 4);
    }

    #[test]
    fn enclave_static_assets_never_reference_another_origin() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("static");
        for file in ["auth.js", "auth.css"] {
            let text = std::fs::read_to_string(dir.join(file)).unwrap();
            for origin in ["http://", "https://"] {
                assert!(
                    !text.contains(origin),
                    "{file} references another origin ({origin})"
                );
            }
        }
    }

    #[test]
    fn rendered_enclave_pages_have_no_external_origin_and_dynamic_values() {
        let sid = "a".repeat(64);
        let id_html = IdentityPage {
            session_id: sid.clone(),
        }
        .render()
        .unwrap();
        let approve_html = ApprovePage {
            session_id: sid.clone(),
            approvals_per_person: 3,
            fake_approve_path: Some(format!("/dev/approve/fake-1?s={sid}")),
            fact_only: false,
        }
        .render()
        .unwrap();
        let q_html = QuestionsPage {
            session_id: sid.clone(),
            checks_json: serde_json::to_string(&vec![CheckItem {
                code: "national_tax",
                label: "국세 체납",
            }])
            .unwrap(),
            ready: false,
            fact_only: false,
        }
        .render()
        .unwrap();
        let notice_html = NoticePage {
            session_id: sid,
            failed_checks: vec![check_label(CheckKind::LocalTax)],
        }
        .render()
        .unwrap();

        for html in [&id_html, &approve_html, &q_html, &notice_html] {
            assert!(!html.contains("http://") && !html.contains("https://"));
        }
        assert!(approve_html.contains("휴대폰에서 인증을 승인해 주세요"));
        assert!(approve_html.contains("총 3번 승인해 주세요"));
        assert!(q_html.contains("카드와 현금영수증 지출은 이미 불러왔어요"));
        assert!(q_html.contains("직접 입력"));
        assert!(notice_html.contains("지방세 체납"));
        assert!(notice_html.contains("대기 중"));
        assert!(notice_html.contains("직접 이야기한 뒤 다시 진행하기"));
        assert!(notice_html.contains("지금 상태 그대로 공개하고 진행하기"));
        for absent in ["국세", "건강보험료", "연체", "카드론"] {
            assert!(!notice_html.contains(absent));
        }
    }

    #[test]
    fn questions_radios_match_engine_answers_exactly() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/questions.html");
        let text = std::fs::read_to_string(path).unwrap();
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        for radio in text.split(r#"type="radio" name=""#).skip(1) {
            let (name, rest) = radio.split_once('"').unwrap();
            let val = rest.split(r#"value=""#).nth(1).unwrap();
            let val = &val[..val.find('"').unwrap()];
            let mut obj = serde_json::json!({
                "allowance_to_parents": "none",
                "rent_by_transfer": "none",
                "other_transfers": "none",
            });
            obj[name] = serde_json::json!(val);
            let parsed: Result<Answers, _> = serde_json::from_value(obj);
            assert!(parsed.is_ok(), "{name}={val} rejected by engine Answers");
            *counts.entry(name.to_owned()).or_default() += 1;
        }
        assert_eq!(
            counts.into_iter().collect::<Vec<_>>(),
            vec![
                ("allowance_to_parents".to_owned(), 7),
                ("other_transfers".to_owned(), 7),
                ("rent_by_transfer".to_owned(), 7),
            ]
        );
    }

    #[test]
    fn return_url_validation_pins_origin_and_restricts_dev_mode_to_loopback() {
        let tok = "0123456789abcdef".repeat(4);

        assert!(validate_return_url(
            &format!("http://127.0.0.1:3000/r/{tok}/return"),
            None,
            true
        ));
        assert!(validate_return_url(
            &format!("http://localhost:3000/r/{tok}/return"),
            None,
            true
        ));
        assert!(validate_return_url(
            &format!("http://[::1]:3000/r/{tok}/return"),
            None,
            true
        ));
        assert!(validate_return_url(
            &format!("http://127.0.0.1/r/{tok}/return"),
            None,
            true
        ));
        assert!(!validate_return_url(
            &format!("https://evil.example/r/{tok}/return"),
            None,
            true
        ));
        assert!(!validate_return_url(
            &format!("http://evil.example/r/{tok}/return"),
            None,
            true
        ));
        assert!(!validate_return_url(
            &format!("http://localhost.evil.example/r/{tok}/return"),
            None,
            true
        ));
        assert!(!validate_return_url(
            &format!("https://127.0.0.1:3000/r/{tok}/return"),
            None,
            true
        ));
        assert!(!validate_return_url(
            &format!("http://127.0.0.1:0/r/{tok}/return"),
            None,
            true
        ));

        assert!(!validate_return_url(
            &format!("http://127.0.0.1:3000/r/{tok}/return"),
            None,
            false
        ));
        assert!(!validate_return_url(
            &format!("https://verify.co/r/{tok}/return"),
            None,
            false
        ));

        assert!(validate_return_url(
            &format!("https://verify.co/r/{tok}/return"),
            Some("https://verify.co"),
            true
        ));
        assert!(validate_return_url(
            &format!("https://verify.co/r/{tok}/return"),
            Some("https://verify.co"),
            false
        ));
        assert!(!validate_return_url(
            &format!("https://evil.example/r/{tok}/return"),
            Some("https://verify.co"),
            true
        ));
        assert!(!validate_return_url(
            &format!("http://127.0.0.1:3000/r/{tok}/return"),
            Some("https://verify.co"),
            true
        ));
        assert!(!validate_return_url(
            &format!("http://verify.co/r/{tok}/return"),
            Some("https://verify.co"),
            false
        ));

        assert!(!validate_return_url(
            &format!("javascript://verify.co/r/{tok}/return"),
            Some("https://verify.co"),
            true
        ));
        assert!(!validate_return_url(
            &format!("https://verify.co/r/{tok}/return?x=1"),
            Some("https://verify.co"),
            true
        ));
        assert!(!validate_return_url(
            &format!("https://verify.co/r/{tok}/return#frag"),
            Some("https://verify.co"),
            true
        ));
        assert!(!validate_return_url(
            "https://verify.co/r/short/return",
            Some("https://verify.co"),
            true
        ));
    }

    #[test]
    fn with_security_headers_sets_csp_on_json_and_static_responses() {
        let json_resp =
            with_security_headers(json_static(StatusCode::OK, r#"{"status":"ok"}"#), false);
        assert_eq!(
            json_resp.headers().get(header::CONTENT_SECURITY_POLICY),
            Some(&header::HeaderValue::from_static(HTML_CSP))
        );
        assert!(
            json_resp
                .headers()
                .get(header::STRICT_TRANSPORT_SECURITY)
                .is_none()
        );
        let empty_headers = hyper::HeaderMap::new();
        let asset_resp = with_security_headers(
            static_asset_cached(
                &empty_headers,
                None,
                b"body{}",
                fnv1a64(b"body{}"),
                "text/css; charset=utf-8",
                "no-cache",
            ),
            true,
        );
        assert_eq!(
            asset_resp.headers().get(header::CONTENT_SECURITY_POLICY),
            Some(&header::HeaderValue::from_static(HTML_CSP))
        );
        assert_eq!(
            asset_resp.headers().get(header::STRICT_TRANSPORT_SECURITY),
            Some(&header::HeaderValue::from_static(HSTS))
        );
        assert!(asset_resp.headers().get(header::ETAG).is_some());

        let hash = fnv1a64(b"body{}");
        let query = format!("v={hash}");
        let immutable_resp = static_asset_cached(
            &empty_headers,
            Some(&query),
            b"body{}",
            hash,
            "text/css; charset=utf-8",
            "no-cache",
        );
        assert_eq!(
            immutable_resp.headers().get(header::CACHE_CONTROL),
            Some(&header::HeaderValue::from_static(
                "public, max-age=31536000, immutable"
            ))
        );

        let mut req_headers = hyper::HeaderMap::new();
        req_headers.insert(
            header::IF_NONE_MATCH,
            immutable_resp.headers().get(header::ETAG).unwrap().clone(),
        );
        let not_modified = static_asset_cached(
            &req_headers,
            Some(&query),
            b"body{}",
            hash,
            "text/css; charset=utf-8",
            "no-cache",
        );
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    }

    #[test]
    fn non_terminal_error_keeps_web_session_return_url() {
        assert!(!is_terminal_error(SessionError::AuthNotStarted));
        assert!(is_terminal_error(SessionError::Expired));
        assert!(is_terminal_error(SessionError::Provider(
            ProviderError::Cancelled
        )));
    }

    #[tokio::test]
    async fn create_session_enforces_return_url_origin_and_sets_csp() {
        use std::io::{Read, Write};

        use enclave::{EnclaveKeys, Provider};
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use hyper_util::rt::TokioIo;
        use tokio::net::TcpListener;

        async fn start_server(
            app_origin: Option<String>,
            dev_mode: bool,
        ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
            let table = Arc::new(crate::local::load_table(None).unwrap());
            let fake = Arc::new(FakeProvider::new());
            let provider: Arc<dyn Provider> = fake.clone();
            let state = Arc::new(EnclaveState {
                keys: Arc::new(KeyRing::single(EnclaveKeys::ephemeral())),
                table: Arc::clone(&table),
                sessions: Arc::new(SessionStore::new(
                    provider,
                    table,
                    SessionStore::DEFAULT_LIMITS,
                )),
                web_sessions: Arc::new(WebSessions::new()),
                report_ttl_secs: 3600,
                dev_fake: dev_mode.then_some(fake),
                codef: None,
                app_origin,
                enclave_origin: None,
                internal_token: None,
                rate_limiter: Arc::new(EnclaveRateLimiter::new()),
            });
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let state = Arc::clone(&state);
                    tokio::spawn(async move {
                        let svc = service_fn(move |req| route(Arc::clone(&state), req));
                        let _ = http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), svc)
                            .await;
                    });
                }
            });
            (addr, handle)
        }

        async fn post_session(addr: std::net::SocketAddr, return_url: &str) -> (u16, String) {
            let now = UnixSeconds::now();
            let body = serde_json::json!({
                "room_id": RoomId::generate(),
                "partner": Partner::A,
                "level": VerifiedLevel::all_checks(),
                "room_expires_at": UnixSeconds(now.0 + 3600),
                "return_url": return_url,
            })
            .to_string();
            tokio::task::spawn_blocking(move || {
                let mut stream = std::net::TcpStream::connect(addr).unwrap();
                let req = format!(
                    "POST /v1/sessions HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(req.as_bytes()).unwrap();
                let mut raw = String::new();
                stream.read_to_string(&mut raw).unwrap();
                let (head, _) = raw.split_once("\r\n\r\n").unwrap();
                let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
                (status, head.to_owned())
            })
            .await
            .unwrap()
        }

        let tok = "0123456789abcdef".repeat(4);

        let (dev_addr, dev_srv) = start_server(None, true).await;
        let (evil_status, evil_head) =
            post_session(dev_addr, &format!("https://evil.example/r/{tok}/return")).await;
        assert_eq!(evil_status, 400);
        assert!(
            evil_head
                .to_ascii_lowercase()
                .contains("content-security-policy:")
        );
        let (loopback_status, _) =
            post_session(dev_addr, &format!("http://127.0.0.1:3000/r/{tok}/return")).await;
        assert_eq!(loopback_status, 201);
        dev_srv.abort();

        let (pinned_addr, pinned_srv) =
            start_server(Some("https://verify.co".to_owned()), true).await;
        let (ok_status, _) =
            post_session(pinned_addr, &format!("https://verify.co/r/{tok}/return")).await;
        assert_eq!(ok_status, 201);
        let (wrong_status, _) = post_session(
            pinned_addr,
            &format!("http://127.0.0.1:3000/r/{tok}/return"),
        )
        .await;
        assert_eq!(wrong_status, 400);
        pinned_srv.abort();

        let (prod_addr, prod_srv) = start_server(None, false).await;
        let (denied_status, _) =
            post_session(prod_addr, &format!("http://127.0.0.1:3000/r/{tok}/return")).await;
        assert_eq!(denied_status, 400);
        prod_srv.abort();
    }

    #[tokio::test]
    async fn ready_to_mint_with_failed_checks_redirects_root_and_questions_to_notice() {
        use enclave::{BirthDate, Carrier, EnclaveKeys, Provider};
        use engine::{AllowanceToParents, OtherTransfers, RentByTransfer};

        let table = Arc::new(crate::local::load_table(None).unwrap());
        let fake = Arc::new(FakeProvider::new());
        let provider: Arc<dyn Provider> = fake.clone();
        let state = EnclaveState {
            keys: Arc::new(KeyRing::single(EnclaveKeys::ephemeral())),
            table: Arc::clone(&table),
            sessions: Arc::new(SessionStore::new(
                provider,
                table,
                SessionStore::DEFAULT_LIMITS,
            )),
            web_sessions: Arc::new(WebSessions::new()),
            report_ttl_secs: 3600,
            dev_fake: Some(fake.clone()),
            codef: None,
            app_origin: None,
            enclave_origin: None,
            internal_token: None,
            rate_limiter: Arc::new(EnclaveRateLimiter::new()),
        };
        let now = UnixSeconds::now();
        let (sid, expires_at) = state
            .sessions
            .create(SessionSpec {
                room_id: RoomId::generate(),
                partner: Partner::A,
                level: VerifiedLevel::all_checks(),
                room_expires_at: UnixSeconds(now.0 + 3600),
                room_anchor_at: None,
            })
            .unwrap();
        state.web_sessions.insert(
            sid.clone(),
            WebMeta {
                return_url: None,
                approvals_per_person: 2,
                handle: None,
                failed_checks: Vec::new(),
                expires_at,
            },
            now,
        );
        let identity = Identity {
            name: "테스트 national-tax".to_owned(),
            birth_date: BirthDate {
                year: 1994,
                month: 4,
                day: 17,
            },
            phone: "01012345678".to_owned(),
            rrn_back: String::new(),
            include_wetax: false,
            carrier: Carrier::Kt,
        };
        let handle = state
            .sessions
            .start_auth(&sid, Secret::new(identity), AuthMethod::Kakao)
            .await
            .unwrap();
        assert!(fake.approve(&handle));
        state
            .sessions
            .set_answers(
                &sid,
                Answers {
                    allowance_to_parents: AllowanceToParents::None,
                    rent_by_transfer: RentByTransfer::None,
                    other_transfers: OtherTransfers::None,
                },
                NetAssets::new(150_000_000).unwrap(),
            )
            .unwrap();
        let preview = state.sessions.finish(&sid).await.unwrap();
        assert!(preview.requires_disclosure);
        state
            .web_sessions
            .set_failed_checks(&sid, &preview.private_result.failed_checks);
        state
            .sessions
            .set_disclosure(&sid, DisclosureChoice::Hold)
            .unwrap();

        let sid_hex = sid.to_hex();
        let expected_location = format!("/s/{sid_hex}/notice");
        for subpath in [sid_hex.clone(), format!("{sid_hex}/questions")] {
            let resp = handle_page(&state, &subpath);
            assert_eq!(resp.status(), StatusCode::SEE_OTHER);
            assert_eq!(
                resp.headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok()),
                Some(expected_location.as_str())
            );
        }
        let notice_resp = handle_page(&state, &format!("{sid_hex}/notice"));
        assert_eq!(notice_resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ready_to_mint_preview_endpoint_and_questions_reload_recover_cleanly() {
        use enclave::{BirthDate, Carrier, EnclaveKeys, Provider};
        use engine::{AllowanceToParents, OtherTransfers, RentByTransfer};

        let table = Arc::new(crate::local::load_table(None).unwrap());
        let fake = Arc::new(FakeProvider::new());
        let provider: Arc<dyn Provider> = fake.clone();
        let state = Arc::new(EnclaveState {
            keys: Arc::new(KeyRing::single(EnclaveKeys::ephemeral())),
            table: Arc::clone(&table),
            sessions: Arc::new(SessionStore::new(
                provider,
                table,
                SessionStore::DEFAULT_LIMITS,
            )),
            web_sessions: Arc::new(WebSessions::new()),
            report_ttl_secs: 3600,
            dev_fake: Some(fake.clone()),
            codef: None,
            app_origin: Some("https://verify.co".to_owned()),
            enclave_origin: None,
            internal_token: None,
            rate_limiter: Arc::new(EnclaveRateLimiter::new()),
        });
        let now = UnixSeconds::now();
        let (sid, expires_at) = state
            .sessions
            .create(SessionSpec {
                room_id: RoomId::generate(),
                partner: Partner::A,
                level: VerifiedLevel::all_checks(),
                room_expires_at: UnixSeconds(now.0 + 3600),
                room_anchor_at: None,
            })
            .unwrap();
        let tok = "0123456789abcdef".repeat(4);
        let return_url = format!("https://verify.co/r/{tok}/return");
        state.web_sessions.insert(
            sid.clone(),
            WebMeta {
                return_url: Some(return_url.clone()),
                approvals_per_person: 2,
                handle: None,
                failed_checks: Vec::new(),
                expires_at: UnixSeconds(expires_at.0 + WEB_META_GRACE_SECS),
            },
            now,
        );
        let identity = Identity {
            name: "테스트 steady".to_owned(),
            birth_date: BirthDate {
                year: 1994,
                month: 4,
                day: 17,
            },
            phone: "01012345678".to_owned(),
            rrn_back: String::new(),
            include_wetax: false,
            carrier: Carrier::Kt,
        };
        let handle = state
            .sessions
            .start_auth(&sid, Secret::new(identity), AuthMethod::Kakao)
            .await
            .unwrap();
        assert!(fake.approve(&handle));
        state
            .sessions
            .set_answers(
                &sid,
                Answers {
                    allowance_to_parents: AllowanceToParents::None,
                    rent_by_transfer: RentByTransfer::None,
                    other_transfers: OtherTransfers::None,
                },
                NetAssets::new(150_000_000).unwrap(),
            )
            .unwrap();
        let expected = state.sessions.finish(&sid).await.unwrap();
        assert!(!expected.requires_disclosure);

        let sid_hex = sid.to_hex();
        let reloaded = handle_page(&state, &format!("{sid_hex}/questions"));
        assert_eq!(reloaded.status(), StatusCode::OK);
        let html = String::from_utf8(
            reloaded
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("data-ready=\"true\""));

        let replayed = state.sessions.preview(&sid).unwrap();
        assert_eq!(replayed, expected);

        state.sessions.evict_expired();
        assert_eq!(
            state.web_sessions.get_return_url(&sid).as_deref(),
            Some(return_url.as_str())
        );
        assert_eq!(
            state.web_sessions.take_return_url(&sid).as_deref(),
            Some(return_url.as_str())
        );
        assert_eq!(state.web_sessions.get_return_url(&sid), None);
    }

    #[tokio::test]
    async fn http_auth_typo_keeps_session_and_preview_endpoint_returns_finish_preview() {
        use std::io::{Read, Write};

        use enclave::{EnclaveKeys, Provider};
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use hyper_util::rt::TokioIo;
        use tokio::net::TcpListener;

        async fn http_req(
            addr: std::net::SocketAddr,
            method: &str,
            path: &str,
            body: Option<&str>,
        ) -> (u16, String, String) {
            let method = method.to_owned();
            let path = path.to_owned();
            let body = body.map(str::to_owned);
            tokio::task::spawn_blocking(move || {
                let mut stream = std::net::TcpStream::connect(addr).unwrap();
                let req = match body {
                    Some(b) => format!(
                        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
                        b.len()
                    ),
                    None => format!(
                        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
                    ),
                };
                stream.write_all(req.as_bytes()).unwrap();
                let mut raw = String::new();
                stream.read_to_string(&mut raw).unwrap();
                let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap();
                let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
                (status, head.to_owned(), resp_body.to_owned())
            })
            .await
            .unwrap()
        }

        let table = Arc::new(crate::local::load_table(None).unwrap());
        let fake = Arc::new(FakeProvider::new());
        let provider: Arc<dyn Provider> = fake.clone();
        let state = Arc::new(EnclaveState {
            keys: Arc::new(KeyRing::single(EnclaveKeys::ephemeral())),
            table: Arc::clone(&table),
            sessions: Arc::new(SessionStore::new(
                provider,
                table,
                SessionStore::DEFAULT_LIMITS,
            )),
            web_sessions: Arc::new(WebSessions::new()),
            report_ttl_secs: 3600,
            dev_fake: Some(fake.clone()),
            codef: None,
            app_origin: Some("https://verify.co".to_owned()),
            enclave_origin: None,
            internal_token: None,
            rate_limiter: Arc::new(EnclaveRateLimiter::new()),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    let svc = service_fn(move |req| route(Arc::clone(&state), req));
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });

        let tok = "0123456789abcdef".repeat(4);
        let now = UnixSeconds::now();
        let create_body = serde_json::json!({
            "room_id": RoomId::generate(),
            "partner": Partner::A,
            "level": VerifiedLevel::all_checks(),
            "room_expires_at": UnixSeconds(now.0 + 3600),
            "return_url": format!("https://verify.co/r/{tok}/return"),
        })
        .to_string();
        let (status, head, resp_body) =
            http_req(addr, "POST", "/v1/sessions", Some(&create_body)).await;
        assert_eq!(status, 201);
        assert!(
            head.to_ascii_lowercase()
                .contains("strict-transport-security: max-age=31536000; includesubdomains")
        );
        let created: serde_json::Value = serde_json::from_str(&resp_body).unwrap();
        let sid = created["session_id"].as_str().unwrap().to_owned();

        let bad_auth = serde_json::json!({
            "identity": {
                "name": "테스트 typo",
                "birth_date": { "year": 1994, "month": 4, "day": 17 },
                "phone": "01012345678",
                "carrier": "kt"
            },
            "method": "kakao"
        })
        .to_string();
        let (bad_status, _, bad_resp) = http_req(
            addr,
            "POST",
            &format!("/v1/sessions/{sid}/auth"),
            Some(&bad_auth),
        )
        .await;
        assert_eq!(bad_status, 404);
        let bad_json: serde_json::Value = serde_json::from_str(&bad_resp).unwrap();
        assert_eq!(bad_json["error"], "not_found");
        assert!(bad_json.get("return_url").is_none());

        let good_auth = serde_json::json!({
            "identity": {
                "name": "테스트 steady",
                "birth_date": { "year": 1994, "month": 4, "day": 17 },
                "phone": "01012345678",
                "carrier": "kt"
            },
            "method": "kakao"
        })
        .to_string();
        let (ok_status, _, ok_resp) = http_req(
            addr,
            "POST",
            &format!("/v1/sessions/{sid}/auth"),
            Some(&good_auth),
        )
        .await;
        assert_eq!(ok_status, 200);
        let handle = enclave::Handle::parse(
            serde_json::from_str::<serde_json::Value>(&ok_resp).unwrap()["handle"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(fake.approve(&handle));

        let ans_body = serde_json::json!({
            "allowance_to_parents": "none",
            "rent_by_transfer": "none",
            "other_transfers": "none",
            "net_assets": 150_000_000_i64
        })
        .to_string();
        let (ans_status, _, _) = http_req(
            addr,
            "POST",
            &format!("/v1/sessions/{sid}/answers"),
            Some(&ans_body),
        )
        .await;
        assert_eq!(ans_status, 200);

        let (fin_status, _, fin_resp) =
            http_req(addr, "POST", &format!("/v1/sessions/{sid}/finish"), None).await;
        assert_eq!(fin_status, 200);

        let (prev_status, _, prev_resp) =
            http_req(addr, "GET", &format!("/v1/sessions/{sid}/preview"), None).await;
        assert_eq!(prev_status, 200);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&prev_resp).unwrap(),
            serde_json::from_str::<serde_json::Value>(&fin_resp).unwrap()
        );
        srv.abort();
    }

    #[test]
    fn internal_token_and_browser_origin_guards_fail_closed() {
        use enclave::{EnclaveKeys, Provider};

        let table = Arc::new(crate::local::load_table(None).unwrap());
        let fake = Arc::new(FakeProvider::new());
        let provider: Arc<dyn Provider> = fake;
        let state = EnclaveState {
            keys: Arc::new(KeyRing::single(EnclaveKeys::ephemeral())),
            table: Arc::clone(&table),
            sessions: Arc::new(SessionStore::new(
                provider,
                table,
                SessionStore::DEFAULT_LIMITS,
            )),
            web_sessions: Arc::new(WebSessions::new()),
            report_ttl_secs: 3600,
            dev_fake: None,
            codef: None,
            app_origin: Some("https://app.fairprove.com".to_owned()),
            enclave_origin: Some("https://auth.fairprove.com".to_owned()),
            internal_token: Some(Zeroizing::new("secret-internal-tok-32b".to_owned())),
            rate_limiter: Arc::new(EnclaveRateLimiter::new()),
        };

        let mut headers = hyper::HeaderMap::new();
        assert!(!internal_authorized(&state, &headers));
        headers.insert(
            INTERNAL_TOKEN_HEADER,
            header::HeaderValue::from_static("wrong-token"),
        );
        assert!(!internal_authorized(&state, &headers));
        headers.insert(
            INTERNAL_TOKEN_HEADER,
            header::HeaderValue::from_static("secret-internal-tok-32b"),
        );
        assert!(internal_authorized(&state, &headers));

        let mut browser_headers = hyper::HeaderMap::new();
        assert!(browser_origin_allowed(&state, &browser_headers));
        browser_headers.insert(
            header::ORIGIN,
            header::HeaderValue::from_static("https://evil.example"),
        );
        assert!(!browser_origin_allowed(&state, &browser_headers));
        browser_headers.insert(
            header::ORIGIN,
            header::HeaderValue::from_static("https://auth.fairprove.com"),
        );
        assert!(browser_origin_allowed(&state, &browser_headers));

        let resp = with_security_headers(json_static(StatusCode::OK, "{}"), true);
        assert_eq!(
            resp.headers().get("permissions-policy"),
            Some(&header::HeaderValue::from_static(PERMISSIONS_POLICY))
        );
    }
}
