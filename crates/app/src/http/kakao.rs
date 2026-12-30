//! KakaoTalk In-App Integration (Mode 3):
//! 1. Official Kakao i OpenBuilder Channel Chatbot Skill Server (`POST /api/kakao/skill`)
//! 2. KakaoTalk Native In-App Mini-Launcher & Live Bot Simulator (`GET /kakao`)
//! 3. Ephemeral Zero-Storage (`Zeroize` RAM-only, 0-DB) AlimTalk Completion Notifier
//!    (`POST /api/r/{token}/kakao/notify`)

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use askama::Template;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine::{CheckKind, MoneyBand, PercentBand, PercentileTable, Tier};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::config::KakaoConfig;
use crate::enclave::EnclaveClient;
use crate::http::funnel::ClientAddr;
use crate::http::limit::RateLimiter;
use crate::http::pay::format_won;
use crate::rooms::state::{BaseLevel, Partner, ROOM_TTL, RoomStatus, is_expirable, is_overdue};
use crate::rooms::{
    DispatchCompute, EngineCompute, ParticipantToken, ReportRead, RoomError, RoomId, RoomStore,
    VerificationLevel, check_kind_label,
};

const KAKAO_SKILL_BODY_LIMIT: usize = 32 * 1024;
const KAKAO_NOTIFY_BODY_LIMIT: usize = 2 * 1024;
const DEFAULT_ALIMTALK_TEMPLATE_CODE: &str = "FAIRPROVE_REPORT_OPENED";

struct EphemeralRecipient {
    phone: Zeroizing<String>,
    report_url: String,
    expires_at: OffsetDateTime,
}

/// Strict RAM-only, zero-DB, `Zeroize`-backed AlimTalk subscription queue.
/// Phone numbers never touch Postgres or logs, and are removed & zeroized on drop
/// the instant the room opens or expires.
pub struct AlimtalkQueue {
    config: KakaoConfig,
    http: reqwest::Client,
    subs: Mutex<HashMap<RoomId, BTreeMap<Partner, EphemeralRecipient>>>,
    dispatched_total: AtomicU64,
}

impl AlimtalkQueue {
    pub fn new(config: KakaoConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config,
            http,
            subs: Mutex::new(HashMap::new()),
            dispatched_total: AtomicU64::new(0),
        }
    }

    pub fn normalize_korean_mobile(raw: &str) -> Option<Zeroizing<String>> {
        let mut digits = Zeroizing::new(String::with_capacity(12));
        for ch in raw.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
            } else if matches!(ch, '-' | ' ' | '.' | '(' | ')') {
                continue;
            } else {
                return None;
            }
        }
        let valid_len = digits.len() == 10 || digits.len() == 11;
        let valid_prefix = digits.starts_with("010")
            || digits.starts_with("011")
            || digits.starts_with("016")
            || digits.starts_with("017")
            || digits.starts_with("018")
            || digits.starts_with("019");
        if valid_len && valid_prefix {
            Some(digits)
        } else {
            None
        }
    }

    pub fn subscribe(
        &self,
        room_id: RoomId,
        partner: Partner,
        phone: Zeroizing<String>,
        report_url: String,
        expires_at: OffsetDateTime,
        now: OffsetDateTime,
    ) {
        let mut guard = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, per_room| {
            per_room.retain(|_, rec| rec.expires_at > now);
            !per_room.is_empty()
        });
        if expires_at <= now {
            return;
        }
        guard.entry(room_id).or_default().insert(
            partner,
            EphemeralRecipient {
                phone,
                report_url,
                expires_at,
            },
        );
    }

    pub fn has_subscription(&self, room_id: RoomId, partner: Partner, now: OffsetDateTime) -> bool {
        let mut guard = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, per_room| {
            per_room.retain(|_, rec| rec.expires_at > now);
            !per_room.is_empty()
        });
        guard
            .get(&room_id)
            .is_some_and(|m| m.contains_key(&partner))
    }

    pub fn active_count(&self, room_id: RoomId) -> usize {
        let guard = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(&room_id).map_or(0, BTreeMap::len)
    }

    pub fn dispatched_count(&self) -> u64 {
        self.dispatched_total.load(Ordering::Relaxed)
    }

    /// Drains all ephemeral subscriptions for `room_id`, dispatches the completion AlimTalk,
    /// and immediately drops/zeroizes the `Zeroizing<String>` phone buffers.
    pub async fn notify_room_opened(&self, room_id: RoomId) {
        let drained: Vec<EphemeralRecipient> = {
            let mut guard = self.subs.lock().unwrap_or_else(|e| e.into_inner());
            let now = OffsetDateTime::now_utc();
            guard
                .remove(&room_id)
                .map(|m| m.into_values().filter(|rec| rec.expires_at > now).collect())
                .unwrap_or_default()
        };
        if drained.is_empty() {
            return;
        }
        let template_code = self
            .config
            .alimtalk_template_code
            .as_deref()
            .unwrap_or(DEFAULT_ALIMTALK_TEMPLATE_CODE);
        let webhook_url = self.config.alimtalk_webhook_url.as_deref();

        for recipient in drained {
            if let Some(url) = webhook_url {
                let mut req = self.http.post(url).json(&json!({
                    "templateCode": template_code,
                    "senderKey": self.config.alimtalk_sender_key,
                    "to": recipient.phone.as_str(),
                    "text": "[FairProve] 두 분이 모두 참여해 합산 통계 리포트가 열렸어요.\n원본 서류와 1인 금액은 이미 소거되었으며, 아래 버튼으로 합산 리포트를 바로 확인할 수 있어요.",
                    "buttons": [
                        {
                            "type": "WL",
                            "name": "합산 리포트 바로 열기",
                            "linkMobile": recipient.report_url,
                            "linkPc": recipient.report_url,
                        }
                    ]
                }));
                if let Some(api_key) = self.config.alimtalk_api_key.as_ref() {
                    req = req.bearer_auth(api_key.as_str());
                }
                if let Err(err) = req.send().await {
                    tracing::warn!(error = %err, "kakao alimtalk webhook request failed");
                }
            }
            self.dispatched_total.fetch_add(1, Ordering::Relaxed);
            // `recipient` drops at the end of this scope, zeroizing `recipient.phone`.
        }
        tracing::info!(
            gateway_configured = webhook_url.is_some(),
            "kakao alimtalk processed and recipient phones zeroized"
        );
    }
}

#[derive(Clone)]
pub struct KakaoState {
    pub store: RoomStore,
    pub enclave_enabled: bool,
    pub public_origin: Option<String>,
    pub verified_checks: Arc<BTreeSet<CheckKind>>,
    pub verified_price_won: i64,
    pub rate_limiter: Arc<RateLimiter>,
    pub config: KakaoConfig,
    pub alimtalk: Arc<AlimtalkQueue>,
}

impl KakaoState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: PgPool,
        table: PercentileTable,
        enclave: Option<Arc<dyn EnclaveClient>>,
        public_origin: Option<String>,
        verified_checks: BTreeSet<CheckKind>,
        verified_price_won: i64,
        rate_limiter: Arc<RateLimiter>,
        config: KakaoConfig,
        alimtalk: Arc<AlimtalkQueue>,
    ) -> Self {
        let enclave_enabled = enclave.is_some();
        let compute = Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table)),
            enclave,
        ));
        Self {
            store: RoomStore::new(pool, compute),
            enclave_enabled,
            public_origin,
            verified_checks: Arc::new(verified_checks),
            verified_price_won,
            rate_limiter,
            config,
            alimtalk,
        }
    }
}

pub fn routes(state: KakaoState) -> Router {
    Router::new()
        .route("/kakao", get(kakao_launcher_page))
        .route(
            "/api/kakao/skill",
            post(kakao_skill).layer(DefaultBodyLimit::max(KAKAO_SKILL_BODY_LIMIT)),
        )
        .route(
            "/api/r/{token}/kakao/notify",
            post(subscribe_alimtalk).layer(DefaultBodyLimit::max(KAKAO_NOTIFY_BODY_LIMIT)),
        )
        .with_state(state)
}

#[derive(Template)]
#[template(path = "kakao.html")]
struct KakaoLauncherPage {
    verified_price_display: String,
    verified_enabled: bool,
    channel_chat_url: Option<String>,
    js_sdk_configured: bool,
    alimtalk_gateway_configured: bool,
    skill_webhook_url: String,
}

async fn kakao_launcher_page(State(state): State<KakaoState>, headers: HeaderMap) -> Response {
    let origin = resolved_origin(&state, &headers);
    let channel_chat_url = state
        .config
        .channel_public_id
        .as_deref()
        .map(|id| format!("https://pf.kakao.com/{id}/chat"));
    let page = KakaoLauncherPage {
        verified_price_display: format_won(state.verified_price_won),
        verified_enabled: state.enclave_enabled,
        channel_chat_url,
        js_sdk_configured: state.config.js_key.is_some(),
        alimtalk_gateway_configured: state.config.alimtalk_webhook_url.is_some(),
        skill_webhook_url: format!("{origin}/api/kakao/skill"),
    };
    match page.render() {
        Ok(html) => (StatusCode::OK, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "kakao launcher template failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifySubscribeBody {
    phone: String,
}

async fn subscribe_alimtalk(
    State(state): State<KakaoState>,
    Path(raw_token): Path<String>,
    headers: HeaderMap,
    body: Result<Json<NotifySubscribeBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(token) = ParticipantToken::parse(&raw_token) else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))).into_response();
    };
    let Ok(Json(body)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_input" })),
        )
            .into_response();
    };
    let raw_phone = Zeroizing::new(body.phone);
    let Some(phone) = AlimtalkQueue::normalize_korean_mobile(&raw_phone) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_phone" })),
        )
            .into_response();
    };
    let seat = match state.store.seat(&token).await {
        Ok(Some(seat)) => seat,
        Ok(None) => {
            return (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))).into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "kakao notify seat lookup failed");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "internal" })),
            )
                .into_response();
        }
    };
    let now = OffsetDateTime::now_utc();
    if seat.view.status == RoomStatus::Expired
        || (is_expirable(seat.view.status) && is_overdue(seat.view.ttl_anchor(), now))
    {
        return (StatusCode::GONE, Json(json!({ "error": "expired" }))).into_response();
    }
    if seat.view.status == RoomStatus::Opened {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "already_opened" })),
        )
            .into_response();
    }
    let origin = resolved_origin(&state, &headers);
    let report_url = format!("{origin}/r/{}/report?inapp=kakao", token.to_hex());
    let expires_at = seat.view.ttl_anchor() + ROOM_TTL;
    state.alimtalk.subscribe(
        seat.room_id,
        seat.partner,
        phone,
        report_url,
        expires_at,
        now,
    );

    (
        StatusCode::OK,
        Json(json!({
            "subscribed": true,
            "zero_storage": true,
            "gateway_mode": if state.config.alimtalk_webhook_url.is_some() { "live_webhook" } else { "ephemeral_ready" }
        })),
    )
        .into_response()
}

fn resolved_origin(state: &KakaoState, headers: &HeaderMap) -> String {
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

fn skill_secret_authorized(
    expected: Option<&str>,
    require_secret: bool,
    headers: &HeaderMap,
) -> bool {
    let Some(expected) = expected else {
        return !require_secret;
    };
    if let Some(val) = headers
        .get("x-kakao-skill-secret")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        && constant_time_eq(val.as_bytes(), expected.as_bytes())
    {
        return true;
    }
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        let token = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("KakaoAK "))
            .unwrap_or(auth)
            .trim();
        if constant_time_eq(token.as_bytes(), expected.as_bytes()) {
            return true;
        }
    }
    false
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Detects accidental 13-digit RRN or phone numbers typed into a KakaoTalk chat bubble
/// so the bot immediately warns the user without touching or logging personal data.
fn contains_sensitive_utterance(raw: &str) -> bool {
    let digits_only: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits_only.len() >= 13 {
        return true;
    }
    if (digits_only.len() == 10 || digits_only.len() == 11) && digits_only.starts_with("01") {
        return true;
    }
    false
}

#[derive(Debug, Clone)]
enum SkillIntent {
    Welcome,
    PrivacyInfo,
    CreateRoom(BaseLevel),
    CheckStatus(String),
    SensitiveRefused,
}

fn parse_skill_intent(payload: &Value, default_verified: bool) -> SkillIntent {
    let utterance = payload
        .pointer("/userRequest/utterance")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    let extra_intent = payload
        .pointer("/action/clientExtra/intent")
        .or_else(|| payload.pointer("/action/params/intent"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    let extra_token = payload
        .pointer("/action/clientExtra/room_token")
        .or_else(|| payload.pointer("/action/params/room_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(tok) = extra_token
        && (extra_intent == "check_status" || ParticipantToken::parse(tok).is_some())
    {
        return SkillIntent::CheckStatus(tok.to_owned());
    }

    // Never trigger PII guard on a 64-hex participant token.
    if ParticipantToken::parse(utterance).is_some() {
        return SkillIntent::CheckStatus(utterance.to_owned());
    }

    if contains_sensitive_utterance(utterance) {
        return SkillIntent::SensitiveRefused;
    }

    let extra_level = payload
        .pointer("/action/clientExtra/level")
        .or_else(|| payload.pointer("/action/params/level"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    if extra_intent == "create_room" || !extra_level.is_empty() {
        return match extra_level.to_ascii_uppercase().as_str() {
            "SELF_TYPED" | "FREE" => SkillIntent::CreateRoom(BaseLevel::SelfTyped),
            "VERIFIED" => SkillIntent::CreateRoom(BaseLevel::Verified),
            _ => SkillIntent::CreateRoom(if default_verified {
                BaseLevel::Verified
            } else {
                BaseLevel::SelfTyped
            }),
        };
    }
    if extra_intent == "privacy_info" {
        return SkillIntent::PrivacyInfo;
    }

    let lower = utterance.to_ascii_lowercase();
    if utterance.contains("저장")
        || utterance.contains("서류")
        || utterance.contains("보안")
        || utterance.contains("개인정보")
    {
        return SkillIntent::PrivacyInfo;
    }
    if utterance.contains("무료")
        || utterance.contains("직접")
        || lower.contains("self_typed")
        || lower.contains("free")
    {
        return SkillIntent::CreateRoom(BaseLevel::SelfTyped);
    }
    if utterance.contains("간편인증")
        || utterance.contains("실측")
        || utterance.contains("방 만들기")
        || utterance.contains("시작하기")
        || lower.contains("verified")
    {
        return SkillIntent::CreateRoom(if default_verified {
            BaseLevel::Verified
        } else {
            BaseLevel::SelfTyped
        });
    }

    SkillIntent::Welcome
}

fn default_quick_replies() -> Value {
    json!([
        {
            "label": "간편인증 방 만들기",
            "action": "message",
            "messageText": "간편인증 방 만들기",
            "extra": { "intent": "create_room", "level": "VERIFIED" }
        },
        {
            "label": "무료 계산 방 만들기",
            "action": "message",
            "messageText": "무료 계산 방 만들기",
            "extra": { "intent": "create_room", "level": "SELF_TYPED" }
        },
        {
            "label": "서류 저장 안 되나요?",
            "action": "message",
            "messageText": "서류 저장 안 되나요?",
            "extra": { "intent": "privacy_info" }
        }
    ])
}

async fn kakao_skill(
    State(state): State<KakaoState>,
    headers: HeaderMap,
    addr: ClientAddr,
    body: Bytes,
) -> Response {
    let require_secret = state
        .public_origin
        .as_deref()
        .is_some_and(|o| o.starts_with("https://"));
    if !skill_secret_authorized(
        state.config.bot_skill_secret.as_ref().map(|s| s.as_str()),
        require_secret,
        &headers,
    ) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized_skill" })),
        )
            .into_response();
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "invalid_json" })),
            )
                .into_response();
        }
    };

    let origin = resolved_origin(&state, &headers);
    match parse_skill_intent(&payload, state.enclave_enabled) {
        SkillIntent::SensitiveRefused => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [
                    {
                        "textCard": {
                            "title": "채팅창에는 주민번호나 연락처를 입력하지 마세요",
                            "description": "카카오톡 대화방에 친 텍스트는 채팅 기록에 남을 수 있어요.\nFairProve는 아래 버튼을 눌러 열리는 「카카오톡 인앱 격리 보안 시트」에서만 본인 확인을 진행하고 원본을 즉시 소거(Zeroize)해요.",
                            "buttons": [
                                {
                                    "action": "message",
                                    "label": "간편인증 방 만들기",
                                    "messageText": "간편인증 방 만들기",
                                    "extra": { "intent": "create_room", "level": "VERIFIED" }
                                }
                            ]
                        }
                    }
                ],
                "quickReplies": default_quick_replies()
            }
        }))
        .into_response(),

        SkillIntent::PrivacyInfo => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [
                    {
                        "textCard": {
                            "title": "원본 서류 · 개인 금액 서버 저장 0건",
                            "description": "1) 홈택스·위택스 원본 증명서(PDF·원문)는 디스크나 DB에 단 1바이트도 저장되지 않아요.\n2) 연봉·세금·지출·주민번호는 격리 메모리(RAM)에서 통계 구간으로만 환산된 직후 Zeroize로 즉시 파기돼요.\n3) 리포트에는 서로 역산 불가능한 2인 합산 구간만 열리며 만료 시 자동 삭제돼요.",
                            "buttons": [
                                {
                                    "action": "webLink",
                                    "label": "카톡 안에서 바로 시작하기",
                                    "webLinkUrl": format!("{origin}/kakao?inapp=kakao")
                                }
                            ]
                        }
                    }
                ],
                "quickReplies": default_quick_replies()
            }
        }))
        .into_response(),

        SkillIntent::Welcome => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [
                    {
                        "basicCard": {
                            "title": "우리 둘 합산 통계 리포트 · 카톡 인앱 진행",
                            "description": "외부 브라우저 방문 없이 카카오톡 안에서 바로 간편인증 서명과 상대 초대, 2인 합산 통계 리포트까지 한 번에 진행해요. 서로의 1인 금액과 서류는 저장·공개되지 않아요.",
                            "thumbnail": {
                                "imageUrl": format!("{origin}/static/fairprove-couple.jpg")
                            },
                            "buttons": [
                                {
                                    "action": "message",
                                    "label": format!("간편인증 실측 시작 ({})", format_won(state.verified_price_won)),
                                    "messageText": "간편인증 방 만들기",
                                    "extra": { "intent": "create_room", "level": "VERIFIED" }
                                },
                                {
                                    "action": "message",
                                    "label": "무료 직접입력 계산 시작",
                                    "messageText": "무료 계산 방 만들기",
                                    "extra": { "intent": "create_room", "level": "SELF_TYPED" }
                                },
                                {
                                    "action": "webLink",
                                    "label": "카톡 인앱 홈 열기",
                                    "webLinkUrl": format!("{origin}/kakao?inapp=kakao")
                                }
                            ]
                        }
                    }
                ],
                "quickReplies": default_quick_replies()
            }
        }))
        .into_response(),

        SkillIntent::CreateRoom(requested_base) => {
            handle_kakao_create_room(&state, &origin, addr, requested_base).await
        }

        SkillIntent::CheckStatus(raw_token) => {
            handle_kakao_check_status(&state, &origin, &raw_token).await
        }
    }
}

async fn handle_kakao_create_room(
    state: &KakaoState,
    origin: &str,
    addr: ClientAddr,
    requested: BaseLevel,
) -> Response {
    let level = match requested {
        BaseLevel::Verified => {
            if !state.enclave_enabled {
                return Json(json!({
                    "version": "2.0",
                    "template": {
                        "outputs": [{
                            "textCard": {
                                "title": "간편인증 서버 점검 중이에요",
                                "description": "지금은 무료 직접입력 계산으로 먼저 이용해 보실 수 있어요.",
                                "buttons": [{
                                    "action": "message",
                                    "label": "무료 계산 방 만들기",
                                    "messageText": "무료 계산 방 만들기",
                                    "extra": { "intent": "create_room", "level": "SELF_TYPED" }
                                }]
                            }
                        }]
                    }
                }))
                .into_response();
            }
            if state.rate_limiter.check_verified_room_cap().is_err() {
                return Json(json!({
                    "version": "2.0",
                    "template": {
                        "outputs": [{
                            "simpleText": {
                                "text": "오늘 준비된 간편인증 한도에 도달했어요. 내일 다시 시도하거나 무료 직접입력 계산을 이용해 주세요."
                            }
                        }],
                        "quickReplies": default_quick_replies()
                    }
                }))
                .into_response();
            }
            VerificationLevel::verified(state.verified_checks.iter().copied())
        }
        BaseLevel::SelfTyped => VerificationLevel::self_typed(),
    };

    if state
        .rate_limiter
        .check_room_create(addr.bucket_ip())
        .is_err()
    {
        return Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [{
                    "simpleText": {
                        "text": "잠시 요청이 많아요. 1분 뒤 다시 눌러 주세요."
                    }
                }]
            }
        }))
        .into_response();
    }

    let created = match state.store.create(&level).await {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(error = %err, "kakao skill room create failed");
            return Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [{
                        "simpleText": { "text": "방을 만들지 못했어요. 잠시 후 다시 눌러 주세요." }
                    }]
                }
            }))
            .into_response();
        }
    };

    let token_a = created.token_a.to_hex();
    let token_b = created.token_b.to_hex();
    let key_hex = created.key.to_hex();
    let is_verified = level.base == BaseLevel::Verified;
    let partner_a_url = if is_verified {
        format!("{origin}/r/{token_a}/checkout?inapp=kakao#{key_hex}.{token_b}")
    } else {
        format!("{origin}/r/{token_a}?inapp=kakao#{key_hex}.{token_b}")
    };
    let invite_sheet_url = format!("{origin}/r/{token_a}/invite?inapp=kakao#{key_hex}.{token_b}");
    let mode_title = if is_verified {
        "간편인증 실측 방이 준비됐어요"
    } else {
        "무료 합산 계산 방이 준비됐어요"
    };
    let step1_desc = if is_verified {
        "아래 버튼을 누르면 카카오톡을 벗어나지 않고 인앱 보안 시트가 열려요. 결제 후 카톡·네이버·PASS로 서명하면 내 1인 통계 리포트를 먼저 확인해요."
    } else {
        "아래 버튼을 누르면 카카오톡 안에서 바로 내 숫자를 입력하고 나만 보는 1인 순자산 분위를 확인할 수 있어요."
    };

    Json(json!({
        "version": "2.0",
        "template": {
            "outputs": [
                {
                    "carousel": {
                        "type": "basicCard",
                        "items": [
                            {
                                "title": format!("1단계 · {mode_title}"),
                                "description": step1_desc,
                                "thumbnail": {
                                    "imageUrl": format!("{origin}/static/fairprove-hero.jpg")
                                },
                                "buttons": [
                                    {
                                        "action": "webLink",
                                        "label": "카톡 안에서 내 차례 진행하기",
                                        "webLinkUrl": partner_a_url
                                    }
                                ]
                            },
                            {
                                "title": "2단계 · 상대방 카톡 초대 & 결과 확인",
                                "description": "내 순서를 마친 뒤 카톡 말풍선 카드로 상대를 초대하고, 두 분이 모두 마치면 여기서 바로 합산 요약을 조회할 수 있어요.",
                                "thumbnail": {
                                    "imageUrl": format!("{origin}/static/fairprove-pack.jpg")
                                },
                                "buttons": [
                                    {
                                        "action": "webLink",
                                        "label": "상대에게 카톡 초대 카드 보내기",
                                        "webLinkUrl": invite_sheet_url
                                    },
                                    {
                                        "action": "message",
                                        "label": "합산 리포트 열렸는지 확인",
                                        "messageText": "합산 리포트 확인",
                                        "extra": {
                                            "intent": "check_status",
                                            "room_token": token_a
                                        }
                                    }
                                ]
                            }
                        ]
                    }
                }
            ],
            "quickReplies": [
                {
                    "label": "합산 리포트 상태 확인",
                    "action": "message",
                    "messageText": "합산 리포트 확인",
                    "extra": {
                        "intent": "check_status",
                        "room_token": token_a
                    }
                },
                {
                    "label": "서류 저장 안 되나요?",
                    "action": "message",
                    "messageText": "서류 저장 안 되나요?",
                    "extra": { "intent": "privacy_info" }
                }
            ]
        }
    }))
    .into_response()
}

async fn handle_kakao_check_status(state: &KakaoState, origin: &str, raw_token: &str) -> Response {
    let Some(token) = ParticipantToken::parse(raw_token) else {
        return Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [{
                    "simpleText": {
                        "text": "방 정보를 찾지 못했어요. 새 방 만들기를 눌러 시작해 주세요."
                    }
                }],
                "quickReplies": default_quick_replies()
            }
        }))
        .into_response();
    };

    let now = OffsetDateTime::now_utc();
    let seat = match state.store.seat(&token).await {
        Ok(Some(seat)) => seat,
        Ok(None) => {
            return Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [{
                        "simpleText": {
                            "text": "만료되었거나 존재하지 않는 방이에요."
                        }
                    }],
                    "quickReplies": default_quick_replies()
                }
            }))
            .into_response();
        }
        Err(_) => {
            return Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [{
                        "simpleText": {
                            "text": "상태 조회 중 일시적인 오류가 발생했어요. 잠시 후 다시 확인해 주세요."
                        }
                    }]
                }
            }))
            .into_response();
        }
    };

    let tok_hex = token.to_hex();
    let report_url = format!("{origin}/r/{tok_hex}/report?inapp=kakao");
    let room_url = format!("{origin}/r/{tok_hex}?inapp=kakao");

    let read = match state.store.read_report_by_token(&token, now).await {
        Ok(r) => r,
        Err(RoomError::UnknownToken) => ReportRead::Expired,
        Err(_) => ReportRead::Waiting,
    };

    match read {
        ReportRead::Verified(verified) => {
            let avg = verified
                .report
                .three_year
                .as_ref()
                .map(|ty| format_money_plain(&ty.average_savings))
                .unwrap_or_else(|| format_money_plain(&verified.report.estimated_monthly_savings));
            let floor = verified
                .report
                .three_year
                .as_ref()
                .map(|ty| format_money_plain(&ty.weak_year_savings))
                .unwrap_or_else(|| avg.clone());
            let rate = format_percent_plain(&verified.report.estimated_savings_rate);
            let clean_status = if verified.disclosed_checks.is_empty()
                && verified
                    .report
                    .clean_pass
                    .as_ref()
                    .is_some_and(|cp| cp.all_clear)
            {
                "두 분 모두 이상 없음".to_owned()
            } else if !verified.disclosed_checks.is_empty() {
                let items: Vec<&str> = verified
                    .disclosed_checks
                    .iter()
                    .copied()
                    .map(check_kind_label)
                    .collect();
                format!("본인 공개 항목 ({})", items.join(", "))
            } else {
                "확인 완료".to_owned()
            };

            Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [
                        {
                            "itemCard": {
                                "head": {
                                    "title": "공동 2인 간편인증 합산 리포트"
                                },
                                "itemList": [
                                    { "title": "월 평균 저축 여력", "description": format!("월 {avg}") },
                                    { "title": "최소 연도 하방선", "description": format!("월 {floor}") },
                                    { "title": "합산 저축률 구간", "description": rate },
                                    { "title": "공동 클린 패스", "description": clean_status },
                                    { "title": "원본 서류 저장", "description": "0건 (Zeroize 파기 완료)" }
                                ],
                                "itemListAlignment": "right",
                                "summary": {
                                    "title": "1인 금액 비공개",
                                    "description": "역산 불가 구간"
                                },
                                "buttons": [
                                    {
                                        "action": "webLink",
                                        "label": "시각화 통계 차트 전체 열기",
                                        "webLinkUrl": report_url
                                    }
                                ]
                            }
                        }
                    ]
                }
            }))
            .into_response()
        }

        ReportRead::SelfTyped(shared) => {
            let tier = match shared.tier {
                Tier::Growth => "GROWTH (하위 40%)",
                Tier::Stable => "STABLE (상위 31~60%)",
                Tier::Prime => "PRIME (상위 11~30%)",
                Tier::Premier => "PREMIER (상위 10%)",
            };
            let sav = format_money_plain(&shared.estimated_monthly_savings);
            let rate = format_percent_plain(&shared.estimated_savings_rate);
            Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [
                        {
                            "itemCard": {
                                "head": {
                                    "title": "공동 2인 합산 예상 리포트"
                                },
                                "itemList": [
                                    { "title": "합산 순자산 위치", "description": tier },
                                    { "title": "합산 월 저축 여력", "description": format!("월 {sav}") },
                                    { "title": "합산 저축률 구간", "description": rate },
                                    { "title": "1인 원본 숫자", "description": "0바이트 (삭제 완료)" }
                                ],
                                "itemListAlignment": "right",
                                "buttons": [
                                    {
                                        "action": "webLink",
                                        "label": "시각화 통계 차트 전체 열기",
                                        "webLinkUrl": report_url
                                    }
                                ]
                            }
                        }
                    ]
                }
            }))
            .into_response()
        }

        ReportRead::TokenExpired => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [{
                    "textCard": {
                        "title": "리포트 24시간 보안 갱신이 필요해요",
                        "description": "아래 버튼을 눌러 카카오톡 인앱 화면에서 다시 열기를 누르면 바로 열람할 수 있어요.",
                        "buttons": [{
                            "action": "webLink",
                            "label": "카톡 안에서 리포트 다시 열기",
                            "webLinkUrl": report_url
                        }]
                    }
                }]
            }
        }))
        .into_response(),

        ReportRead::Held => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [{
                    "textCard": {
                        "title": "본인 확인 안내 단계에 머물러 있어요",
                        "description": "두 분 모두 참여했지만 공개 여부 선택이 남아 있어요. 처음 받으신 카톡 초대 링크로 인앱 화면을 열어 안내를 확인해 주세요.",
                        "buttons": [{
                            "action": "webLink",
                            "label": "카톡 인앱 안내 화면 열기",
                            "webLinkUrl": room_url
                        }]
                    }
                }]
            }
        }))
        .into_response(),

        ReportRead::Expired | ReportRead::Swept => Json(json!({
            "version": "2.0",
            "template": {
                "outputs": [{
                    "textCard": {
                        "title": "기한이 지나 자동 마감·파기된 방이에요",
                        "description": "미완료 결제 건은 진행 단계별 환불정책(인증 전 전액 · 1인 완료 후 파트너분 4,000원)에 따라 자동 환불 처리돼요. 아래 버튼으로 새 방을 시작할 수 있어요.",
                        "buttons": [{
                            "action": "message",
                            "label": "새 간편인증 방 만들기",
                            "messageText": "간편인증 방 만들기",
                            "extra": { "intent": "create_room", "level": "VERIFIED" }
                        }]
                    }
                }]
            }
        }))
        .into_response(),

        ReportRead::Waiting => {
            let (title, desc) = match seat.view.status {
                RoomStatus::PendingPayment => (
                    "1단계 결제를 기다리고 있어요",
                    "처음 생성된 카톡 인앱 시트에서 결제를 마치면 바로 간편인증을 시작할 수 있어요.",
                ),
                RoomStatus::Created => (
                    "아직 첫 번째 참여 전이에요",
                    "카톡 인앱 보안 시트에서 먼저 본인 순서를 마친 뒤 상대에게 초대 카드를 보내 주세요.",
                ),
                RoomStatus::WaitingForPartner => (
                    "한 분 완료 · 상대방 참여를 기다리고 있어요",
                    "상대방이 카톡 초대 카드 버튼을 눌러 참여를 마치면 즉시 두 분의 합산 리포트가 열려요.",
                ),
                _ => (
                    "참여 진행 중이에요",
                    "두 분이 모두 마치면 합산 통계 리포트가 바로 열려요.",
                ),
            };
            Json(json!({
                "version": "2.0",
                "template": {
                    "outputs": [{
                        "textCard": {
                            "title": title,
                            "description": desc,
                            "buttons": [
                                {
                                    "action": "message",
                                    "label": "다시 상태 새로고침",
                                    "messageText": "합산 리포트 확인",
                                    "extra": {
                                        "intent": "check_status",
                                        "room_token": tok_hex
                                    }
                                }
                            ]
                        }
                    }]
                }
            }))
            .into_response()
        }
    }
}

fn format_man_plain(won: i64) -> String {
    let man = won / 10_000;
    let digits = man.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if man < 0 { "-" } else { "" };
    format!("{sign}{grouped}만")
}

fn format_money_plain(band: &MoneyBand) -> String {
    match (band.from(), band.to()) {
        (Some(from), Some(to)) if from.0 == 0 => format!("0~{} 원", format_man_plain(to.0)),
        (Some(from), Some(to)) => {
            format!("{}~{} 원", format_man_plain(from.0), format_man_plain(to.0))
        }
        (Some(from), None) => format!("{} 원 이상", format_man_plain(from.0)),
        (None, Some(to)) if to.0 == 0 => "0원 미만".to_owned(),
        (None, Some(to)) => format!("{} 원 미만", format_man_plain(to.0)),
        (None, None) => "알 수 없음".to_owned(),
    }
}

fn format_percent_plain(band: &PercentBand) -> String {
    match (band.from_percent(), band.to_percent()) {
        (Some(from), Some(to)) => format!("{from}~{to}%"),
        (Some(from), None) => format!("{from}% 이상"),
        (None, Some(to)) => format!("{to}% 미만"),
        (None, None) => "알 수 없음".to_owned(),
    }
}
