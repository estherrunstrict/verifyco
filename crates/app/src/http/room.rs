//! The couple calculator pages and room JSON APIs. The room key never reaches the server in a
//! URL: room.js reads it from the fragment and sends it in a POST body, and nothing logs a body.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use askama::Template;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use enclave::{PartnerToken, SessionSpec, UnixSeconds};
use engine::{
    CheckKind, Citation, CleanPass, Method, MoneyBand, PercentBand, PercentileTable, PrivateResult,
    SegmentKey, Sex, SharedReport, ThreeYear, Tier, Trend, Variation,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::config::{
    DEFAULT_APPROVALS_PER_PERSON, DEFAULT_ENCLAVE_DAILY_CAP, DEFAULT_RESULT_RETENTION_DAYS,
    DEFAULT_VERIFIED_PRICE_WON,
};
use crate::enclave::EnclaveClient;
use crate::http::funnel::{Client, ClientAddr, Marks};
use crate::http::limit::{
    EnclavePermit, LimitKind, RateLimiter, api_limit_response, page_limit_response,
    render_limited_page,
};
use crate::http::pay::format_won;
use crate::rooms::compute::{MAX_INPUT_BYTES, MAX_TOKEN_BYTES};
use crate::rooms::state::{BaseLevel, ROOM_TTL, TransitionError, is_expirable, is_overdue};
use crate::rooms::{
    AuthFailReason, ComputeError, DispatchCompute, EngineCompute, MAX_AUTH_SESSIONS_PER_PARTNER,
    ParticipantSeat, ParticipantToken, Partner, PartnerHold, PartnerInput, ReportRead, RoomError,
    RoomKey, RoomStatus, RoomStore, Submission, VerificationLevel, VerifiedReport,
    check_kind_label, check_kind_str,
};

const SUBMIT_BODY_LIMIT: usize = MAX_INPUT_BYTES + 4 * 1024;
const KEY_BODY_LIMIT: usize = 2 * 1024;
const CREATE_BODY_LIMIT: usize = 2 * 1024;

#[derive(Clone)]
pub struct RoomsOptions {
    pub enclave: Option<Arc<dyn EnclaveClient>>,
    pub enclave_origin: Option<String>,
    pub public_origin: Option<String>,
    pub verified_checks: BTreeSet<CheckKind>,
    pub verified_price_won: i64,
    pub approvals_per_person: u8,
    pub result_retention_days: u32,
    pub rate_limiter: Arc<RateLimiter>,
    pub kakao_js_key: Option<String>,
    pub alimtalk: Option<Arc<crate::http::kakao::AlimtalkQueue>>,
}

#[derive(Clone)]
pub struct Rooms {
    store: RoomStore,
    table: Arc<PercentileTable>,
    enclave: Option<Arc<dyn EnclaveClient>>,
    enclave_origin: Option<String>,
    public_origin: Option<String>,
    verified_checks: Arc<BTreeSet<CheckKind>>,
    verified_price_won: i64,
    approvals_per_person: u8,
    result_retention_days: u32,
    rate_limiter: Arc<RateLimiter>,
    kakao_js_key: Option<String>,
    alimtalk: Option<Arc<crate::http::kakao::AlimtalkQueue>>,
}

impl Rooms {
    pub fn new(pool: PgPool, table: PercentileTable) -> Self {
        Self::with_enclave(pool, table, None, CheckKind::ALL.into_iter().collect())
    }

    pub fn with_enclave(
        pool: PgPool,
        table: PercentileTable,
        enclave: Option<Arc<dyn EnclaveClient>>,
        verified_checks: BTreeSet<CheckKind>,
    ) -> Self {
        Self::with_options(
            pool,
            table,
            RoomsOptions {
                enclave,
                enclave_origin: None,
                public_origin: None,
                verified_checks,
                verified_price_won: DEFAULT_VERIFIED_PRICE_WON,
                approvals_per_person: DEFAULT_APPROVALS_PER_PERSON,
                result_retention_days: DEFAULT_RESULT_RETENTION_DAYS,
                rate_limiter: Arc::new(RateLimiter::new(DEFAULT_ENCLAVE_DAILY_CAP)),
                kakao_js_key: None,
                alimtalk: None,
            },
        )
    }

    pub fn with_options(pool: PgPool, table: PercentileTable, options: RoomsOptions) -> Self {
        let compute = Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table.clone())),
            options.enclave.clone(),
        ));
        Self {
            store: RoomStore::new(pool, compute),
            table: Arc::new(table),
            enclave: options.enclave,
            enclave_origin: options.enclave_origin,
            public_origin: options.public_origin,
            verified_checks: Arc::new(options.verified_checks),
            verified_price_won: options.verified_price_won,
            approvals_per_person: options.approvals_per_person,
            result_retention_days: options.result_retention_days,
            rate_limiter: options.rate_limiter,
            kakao_js_key: options.kakao_js_key,
            alimtalk: options.alimtalk,
        }
    }
}

pub fn routes(rooms: Rooms) -> Router {
    Router::new()
        .route("/", get(start))
        .route("/home", get(home_page))
        .route("/privacy", get(privacy_page))
        .route("/terms", get(terms_page))
        .route("/refund", get(refund_page))
        .route("/limited", get(limited_page))
        .route("/static/room.js", get(script))
        .route("/static/room.css", get(style))
        .route("/static/home.css", get(home_style))
        .route("/static/fairprove-logo.jpg", get(fairprove_logo))
        .route("/static/fairprove-hero.jpg", get(fairprove_hero))
        .route("/static/fairprove-pack.jpg", get(fairprove_pack))
        .route("/static/fairprove-couple.jpg", get(fairprove_couple))
        .route("/static/PretendardVariable.woff2", get(font))
        .route(
            "/api/rooms",
            post(create).layer(DefaultBodyLimit::max(CREATE_BODY_LIMIT)),
        )
        .route("/r/{token}", get(room_page))
        .route("/r/{token}/input", get(input_page))
        .route("/r/{token}/consent", get(consent_page))
        .route("/r/{token}/return", get(return_page))
        .route("/r/{token}/private", get(private_verified_page))
        .route("/r/{token}/invite", get(invite_page))
        .route("/r/{token}/report", get(report_page))
        .route("/api/r/{token}/status", get(status))
        .route(
            "/api/r/{token}/auth/start",
            post(auth_start).layer(DefaultBodyLimit::max(KEY_BODY_LIMIT)),
        )
        .route(
            "/api/r/{token}/submit",
            post(submit).layer(DefaultBodyLimit::max(SUBMIT_BODY_LIMIT)),
        )
        .route(
            "/api/r/{token}/disclose",
            post(disclose).layer(DefaultBodyLimit::max(KEY_BODY_LIMIT)),
        )
        .route(
            "/api/r/{token}/reverify",
            post(reverify).layer(DefaultBodyLimit::max(SUBMIT_BODY_LIMIT)),
        )
        .route(
            "/api/r/{token}/private",
            post(private_api).layer(DefaultBodyLimit::max(KEY_BODY_LIMIT)),
        )
        .route("/api/r/{token}/report", get(report_api))
        .route("/api/r/{token}/report/refresh", post(report_refresh))
        .with_state(rooms)
}

/// Adds the request log, the not-found page, origin checks, and security headers to the app.
pub fn wrap(app: Router, hsts: bool, public_origin: Option<String>) -> Router {
    app.route_layer(middleware::from_fn(log_request))
        .layer(middleware::from_fn_with_state(public_origin, origin_guard))
        .fallback(not_found)
        .layer(middleware::map_response(move |response| {
            security_headers(response, hsts)
        }))
}

async fn origin_guard(
    State(public_origin): State<Option<String>>,
    request: Request,
    next: middleware::Next,
) -> Response {
    if matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) || matches!(
        request.uri().path(),
        "/api/pay/webhook" | "/a2a/jsonrpc" | "/api/kakao/skill"
    ) {
        return next.run(request).await;
    }
    let mut origins = request.headers().get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return next.run(request).await;
    };
    let allowed = origins.next().is_none()
        && origin.to_str().ok().is_some_and(|raw| {
            origin_matches_request(raw, public_origin.as_deref(), request.headers())
        });
    if !allowed {
        return api_error(StatusCode::FORBIDDEN, "forbidden_origin");
    }
    next.run(request).await
}

fn is_same_origin_fetch(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all("sec-fetch-site").iter();
    let Some(first) = values.next() else {
        return false;
    };
    values.next().is_none()
        && first
            .to_str()
            .ok()
            .is_some_and(|raw| raw.trim().eq_ignore_ascii_case("same-origin"))
}

fn origin_matches_request(
    raw_origin: &str,
    public_origin: Option<&str>,
    headers: &HeaderMap,
) -> bool {
    let candidate = raw_origin.trim();
    if candidate.eq_ignore_ascii_case("null") {
        return is_same_origin_fetch(headers);
    }
    if let Some(expected) = public_origin {
        return candidate.eq_ignore_ascii_case(expected.trim_end_matches('/'));
    }
    let Some((scheme, authority)) = candidate.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if !is_loopback_host(authority) {
        return false;
    }
    match headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        Some(host) => is_loopback_host(host) && authority.eq_ignore_ascii_case(host),
        None => true,
    }
}

async fn log_request(request: Request, next: middleware::Next) -> Response {
    let method = request.method().clone();
    let route = request.extensions().get::<MatchedPath>().cloned();
    let started = Instant::now();
    let response = next.run(request).await;
    let route = route.as_ref().map_or("-", MatchedPath::as_str);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(
        %method,
        route,
        status = response.status().as_u16(),
        ms = %format_args!("{ms:.2}"),
        "request"
    );
    response
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; \
    img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'";

const KAKAO_INVITE_CSP: &str = "default-src 'self'; \
    script-src 'self' https://t1.kakaocdn.net; \
    style-src 'self'; font-src 'self'; \
    img-src 'self' data: https://*.kakaocdn.net; \
    connect-src 'self' https://*.kakao.com; \
    frame-src https://*.kakao.com; \
    base-uri 'none'; form-action 'self' https://*.kakao.com; \
    frame-ancestors 'none'";

const HSTS: &str = "max-age=31536000; includeSubDomains";

async fn security_headers(mut response: Response, hsts: bool) -> Response {
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(CSP));
    if hsts {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static(HSTS),
        );
    }
    response
}

/// Where a partner stands in their room, which decides the page they see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    PendingPayment,
    Join { other_done: bool },
    Input,
    Waiting,
    Held,
    Opened,
    Expired,
}

fn seat_stage(seat: &ParticipantSeat, now: OffsetDateTime) -> Stage {
    if seat.view.status == RoomStatus::Expired
        || (is_expirable(seat.view.status) && is_overdue(seat.view.ttl_anchor(), now))
    {
        return Stage::Expired;
    }
    if seat.view.status == RoomStatus::PendingPayment {
        return Stage::PendingPayment;
    }
    if seat.view.status == RoomStatus::Opened {
        return Stage::Opened;
    }
    if seat.view.status == RoomStatus::Held {
        return Stage::Held;
    }
    let me_done = seat.view.sealed_by.contains(&seat.partner);
    let other_done = seat.view.sealed_by.contains(&seat.partner.other());
    match (me_done, seat.partner) {
        (true, _) => Stage::Waiting,
        (false, Partner::A) => Stage::Input,
        (false, Partner::B) => Stage::Join { other_done },
    }
}

fn days_left(seat: &ParticipantSeat, now: OffsetDateTime) -> i64 {
    let left = (seat.view.ttl_anchor() + ROOM_TTL - now).whole_seconds();
    ((left + 86_399) / 86_400).clamp(1, ROOM_TTL.whole_days())
}

#[derive(Debug)]
enum Failure {
    NotFound,
    Internal,
}

impl From<RoomError> for Failure {
    fn from(err: RoomError) -> Self {
        tracing::error!(error = %err, "room read failed");
        Failure::Internal
    }
}

impl Rooms {
    async fn seat(&self, raw_token: &str) -> Result<(ParticipantToken, ParticipantSeat), Failure> {
        let token = ParticipantToken::parse(raw_token).ok_or(Failure::NotFound)?;
        let seat = self.store.seat(&token).await?.ok_or(Failure::NotFound)?;
        Ok((token, seat))
    }

    async fn ended(&self, token: &ParticipantToken, seat: &ParticipantSeat) -> Response {
        if seat.view.status != RoomStatus::Expired {
            match self
                .store
                .expire_room(seat.room_id, OffsetDateTime::now_utc())
                .await
            {
                Ok(true) => {}
                Ok(false) => return to_room(token).into_response(),
                Err(err) => {
                    tracing::error!(error = %err, "expiring the room failed");
                    return failure_page(Failure::Internal);
                }
            }
        }
        render(ExpiredPage, StatusCode::OK)
    }

    async fn check_participant_exists(&self, token: &ParticipantToken) -> Result<bool, Response> {
        match self.store.has_participant(token).await {
            Ok(found) => Ok(found),
            Err(err) => Err(room_error_response(err)),
        }
    }
}

// ---- pages ----

#[derive(Template)]
#[template(path = "privacy.html")]
struct PrivacyPage {
    result_retention_days: u32,
}

#[derive(Template)]
#[template(path = "terms.html")]
struct TermsPage;

#[derive(Template)]
#[template(path = "refund.html")]
struct RefundPage;

#[derive(Template)]
#[template(path = "start.html")]
struct StartPage {
    verified_price_display: String,
    daily_cap_reached: bool,
    daily_cap_display: String,
    daily_remaining_display: String,
}

#[derive(Template)]
#[template(path = "join.html")]
struct JoinPage {
    token: String,
    other_done: bool,
    verified: bool,
    level_label: &'static str,
    arrears_item: Option<String>,
}

#[derive(Template)]
#[template(path = "consent.html")]
struct ConsentPage {
    token: String,
    arrears_item: Option<String>,
    approvals_per_person: u8,
    max_attempts: i64,
    remaining_attempts: i64,
    limit_reached: bool,
}

#[derive(Template)]
#[template(path = "return.html")]
struct ReturnPage {
    token: String,
    is_error: bool,
    is_reverify: bool,
    error_title: &'static str,
    error_body: &'static str,
    can_retry: bool,
    remaining_attempts: i64,
    max_attempts: i64,
}

#[derive(Template)]
#[template(path = "input.html")]
struct InputPage {
    token: String,
    partner_a: bool,
    level: String,
    level_label: &'static str,
}

#[derive(Template)]
#[template(path = "invite.html")]
struct InvitePage {
    token: String,
    me_done: bool,
    verified: bool,
    level_label: &'static str,
    arrears_item: Option<String>,
    kakao_js_key: Option<String>,
    alimtalk_subscribed: bool,
}

#[derive(Template)]
#[template(path = "waiting.html")]
struct WaitingPage {
    token: String,
    partner_a: bool,
    verified: bool,
    me_done: bool,
    other_done: bool,
    days_left: i64,
    alimtalk_subscribed: bool,
}

#[derive(Template)]
#[template(path = "hold.html")]
struct HoldPage {
    token: String,
}

#[derive(Template)]
#[template(path = "notice.html")]
struct NoticePage {
    token: String,
    can_reverify: bool,
    remaining_attempts: i64,
    max_attempts: i64,
}

#[derive(Template)]
#[template(path = "private.html")]
struct PrivatePage {
    token: String,
    verified: bool,
    checks_json: String,
    segment: String,
    percentile: u8,
    top_percent: u8,
    rank_badge: &'static str,
    rank_verdict: String,
    deciles: Vec<DecileCol>,
    source: SourceView,
    published: bool,
    next: Next,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DecileCol {
    idx: u8,
    label: &'static str,
    is_reached: bool,
    is_current: bool,
    is_median_edge: bool,
}

#[derive(Serialize)]
struct CheckDescriptor {
    code: &'static str,
    label: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Invite,
    Wait,
    Notice,
    Report,
}

#[derive(Template)]
#[template(path = "report.html")]
struct ReportPage {
    token: String,
    content: ReportContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReportContent {
    Active(Box<ReportView>),
    TokenExpired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CleanPassView {
    all_clear: bool,
    all_clear_line: String,
    disclosed_items: Vec<&'static str>,
    clear_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SavingsDistCol {
    idx: u8,
    label: &'static str,
    tag: &'static str,
    is_mean: bool,
    is_floor: bool,
    is_span: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RateScaleCol {
    label: &'static str,
    is_active: bool,
    is_avg_bench: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ThreeYearView {
    partial_years_note: Option<String>,
    has_multi_year: bool,
    average_savings: String,
    weak_year_savings: String,
    savings_rate: String,
    savings_dist: Vec<SavingsDistCol>,
    rate_cols: Vec<RateScaleCol>,
    spend_svg_width: u16,
    sav_svg_width: u16,
    rate_badge: &'static str,
    rate_verdict: &'static str,
    variation: Option<&'static str>,
    trend_label: Option<&'static str>,
    trend_class: Option<&'static str>,
    negative_savings: bool,
}

#[derive(Template)]
#[template(path = "expired.html")]
struct ExpiredPage;

#[derive(Template)]
#[template(path = "missing.html")]
struct MissingPage;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportView {
    verified: bool,
    segment: String,
    tier: &'static str,
    tier_range: &'static str,
    scale: Vec<ScaleStep>,
    savings: String,
    savings_rate: String,
    savings_dist: Vec<SavingsDistCol>,
    rate_cols: Vec<RateScaleCol>,
    spend_svg_width: u16,
    sav_svg_width: u16,
    rate_badge: &'static str,
    rate_verdict: &'static str,
    negative_savings: bool,
    clean_pass: Option<CleanPassView>,
    three_year: Option<ThreeYearView>,
    source: SourceView,
    published: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceView {
    Line(String),
    Kosis(Box<KosisSource>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KosisSource {
    lead_producer: String,
    citation: Citation,
}

impl SourceView {
    fn new(line: &str, citation: Option<&Citation>) -> Self {
        match citation {
            Some(c) => {
                let producer = &c.attribution.producer;
                SourceView::Kosis(Box::new(KosisSource {
                    lead_producer: producer
                        .split('·')
                        .next()
                        .unwrap_or(producer)
                        .trim()
                        .to_owned(),
                    citation: c.clone(),
                }))
            }
            None => SourceView::Line(line.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScaleStep {
    idx: u8,
    name: &'static str,
    range: &'static str,
    pop_share: &'static str,
    current: bool,
    reached: bool,
}

impl CleanPassView {
    fn new(clean_pass: &CleanPass, disclosed_checks: &[CheckKind]) -> Self {
        let disclosed_set: BTreeSet<CheckKind> = disclosed_checks.iter().copied().collect();
        let all_clear = clean_pass.all_clear && disclosed_set.is_empty();
        let all_clear_line = format_clear_line(&clean_pass.checked);
        let disclosed_items: Vec<&'static str> = CheckKind::ALL
            .into_iter()
            .filter(|k| disclosed_set.contains(k))
            .map(check_kind_label)
            .collect();
        let remaining_clear: Vec<CheckKind> = CheckKind::ALL
            .into_iter()
            .filter(|k| clean_pass.checked.contains(k) && !disclosed_set.contains(k))
            .collect();
        let clear_summary =
            (!remaining_clear.is_empty()).then(|| format_clear_line(&remaining_clear));
        Self {
            all_clear,
            all_clear_line,
            disclosed_items,
            clear_summary,
        }
    }
}

impl ThreeYearView {
    fn new(ty: &ThreeYear, savings_rate: &PercentBand) -> Self {
        let has_multi_year = ty.years_used >= 2;
        let rate_idx = percent_band_index(savings_rate);
        let (spend_svg_width, sav_svg_width) = cashflow_svg_widths(rate_idx);
        Self {
            partial_years_note: (ty.years_used < 3)
                .then(|| format!("{}년 자료로 계산했어요", ty.years_used)),
            has_multi_year,
            average_savings: money_band(&ty.average_savings),
            weak_year_savings: money_band(&ty.weak_year_savings),
            savings_rate: percent_band(savings_rate),
            savings_dist: build_savings_dist(
                &ty.average_savings,
                has_multi_year.then_some(&ty.weak_year_savings),
            ),
            rate_cols: build_rate_cols(rate_idx),
            spend_svg_width,
            sav_svg_width,
            rate_badge: rate_badge_label(rate_idx),
            rate_verdict: rate_verdict_label(rate_idx),
            variation: ty.variation.map(variation_label),
            trend_label: ty.trend.map(trend_label),
            trend_class: ty.trend.map(trend_class),
            negative_savings: ty.average_savings.to().is_some_and(|to| to.0 <= 0)
                || ty.weak_year_savings.to().is_some_and(|to| to.0 <= 0),
        }
    }
}

impl ReportView {
    fn self_typed(report: &SharedReport) -> Self {
        Self::build(report, false, None, None)
    }

    fn verified(verified: &VerifiedReport) -> Self {
        let clean_pass = verified
            .report
            .clean_pass
            .as_ref()
            .map(|cp| CleanPassView::new(cp, &verified.disclosed_checks));
        let three_year = verified
            .report
            .three_year
            .as_ref()
            .map(|ty| ThreeYearView::new(ty, &verified.report.estimated_savings_rate));
        Self::build(&verified.report, true, clean_pass, three_year)
    }

    fn build(
        report: &SharedReport,
        verified: bool,
        clean_pass: Option<CleanPassView>,
        three_year: Option<ThreeYearView>,
    ) -> Self {
        let tiers = [Tier::Growth, Tier::Stable, Tier::Prime, Tier::Premier];
        let current_tier_idx = tiers.iter().position(|t| *t == report.tier).unwrap_or(0);
        let rate_idx = percent_band_index(&report.estimated_savings_rate);
        let (spend_svg_width, sav_svg_width) = cashflow_svg_widths(rate_idx);
        Self {
            verified,
            segment: segment_label(&report.segment, report.method),
            tier: tier_name(report.tier),
            tier_range: tier_range(report.tier),
            scale: tiers
                .into_iter()
                .enumerate()
                .map(|(idx, t)| ScaleStep {
                    idx: idx as u8,
                    name: tier_name(t),
                    range: tier_scale_range(t),
                    pop_share: tier_pop_share(t),
                    current: t == report.tier,
                    reached: idx <= current_tier_idx,
                })
                .collect(),
            savings: money_band(&report.estimated_monthly_savings),
            savings_rate: percent_band(&report.estimated_savings_rate),
            savings_dist: build_savings_dist(&report.estimated_monthly_savings, None),
            rate_cols: build_rate_cols(rate_idx),
            spend_svg_width,
            sav_svg_width,
            rate_badge: rate_badge_label(rate_idx),
            rate_verdict: rate_verdict_label(rate_idx),
            negative_savings: report
                .estimated_monthly_savings
                .to()
                .is_some_and(|to| to.0 <= 0),
            clean_pass,
            three_year,
            source: SourceView::new(&report.source, report.citation.as_ref()),
            published: report.method == Method::PublishedScaled,
        }
    }
}

fn render(page: impl Template, status: StatusCode) -> Response {
    match page.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "template failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn failure_page(failure: Failure) -> Response {
    match failure {
        Failure::NotFound => render(MissingPage, StatusCode::NOT_FOUND),
        Failure::Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Html("<!doctype html><meta charset=utf-8><p>잠시 후 다시 시도해 주세요.</p>"),
        )
            .into_response(),
    }
}

fn to_checkout(token: &ParticipantToken) -> Redirect {
    Redirect::to(&format!("/r/{}/checkout", token.to_hex()))
}

fn to_room(token: &ParticipantToken) -> Redirect {
    Redirect::to(&format!("/r/{}", token.to_hex()))
}

fn to_consent(token: &ParticipantToken) -> Redirect {
    Redirect::to(&format!("/r/{}/consent", token.to_hex()))
}

fn level_label(level: &VerificationLevel) -> &'static str {
    match level.base {
        BaseLevel::SelfTyped => "숫자 직접 입력",
        BaseLevel::Verified => "간편인증 리포트",
    }
}

fn check_short_name(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::NationalTax => "국세",
        CheckKind::LocalTax => "지방세",
        CheckKind::HealthInsurance => "건강보험료",
    }
}

fn format_arrears_item(checks: &BTreeSet<CheckKind>) -> Option<String> {
    let names: Vec<&'static str> = CheckKind::ALL
        .into_iter()
        .filter(|k| checks.contains(k))
        .map(check_short_name)
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(format!("{} 체납 여부", names.join("·")))
    }
}

fn format_clear_line(checks: &[CheckKind]) -> String {
    let names: Vec<&'static str> = CheckKind::ALL
        .into_iter()
        .filter(|k| checks.contains(k))
        .map(check_short_name)
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!("{} 체납 없음", names.join("·"))
    }
}

fn variation_label(v: Variation) -> &'static str {
    match v {
        Variation::Small => "작아요",
        Variation::Medium => "보통",
        Variation::Large => "커요",
    }
}

fn trend_label(t: Trend) -> &'static str {
    match t {
        Trend::Rising => "늘고 있어요",
        Trend::Flat => "비슷해요",
        Trend::Falling => "줄고 있어요",
    }
}

fn trend_class(t: Trend) -> &'static str {
    match t {
        Trend::Rising => "trend-rising",
        Trend::Flat => "trend-flat",
        Trend::Falling => "trend-falling",
    }
}

fn checks_json_for(checks: &BTreeSet<CheckKind>) -> String {
    let items: Vec<CheckDescriptor> = CheckKind::ALL
        .into_iter()
        .filter(|k| checks.contains(k))
        .map(|k| CheckDescriptor {
            code: check_kind_str(k),
            label: check_kind_label(k),
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned())
}

async fn not_found() -> Response {
    failure_page(Failure::NotFound)
}

fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    grouped
}

#[derive(Deserialize)]
struct LimitedQuery {
    kind: Option<String>,
}

async fn privacy_page(State(rooms): State<Rooms>) -> Response {
    render(
        PrivacyPage {
            result_retention_days: rooms.result_retention_days,
        },
        StatusCode::OK,
    )
}

async fn terms_page() -> Response {
    render(TermsPage, StatusCode::OK)
}

async fn refund_page() -> Response {
    render(RefundPage, StatusCode::OK)
}

async fn limited_page(Query(query): Query<LimitedQuery>) -> Response {
    render_limited_page(LimitKind::from_query(query.kind.as_deref()), None)
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage {
    verified_price_display: String,
}

async fn home_page(State(rooms): State<Rooms>) -> Response {
    render(
        HomePage {
            verified_price_display: format_won(rooms.verified_price_won),
        },
        StatusCode::OK,
    )
}

async fn start(State(rooms): State<Rooms>) -> Response {
    let cap = rooms.rate_limiter.daily_cap_status();
    render(
        StartPage {
            verified_price_display: format_won(rooms.verified_price_won),
            daily_cap_reached: cap.is_reached(),
            daily_cap_display: format_count(cap.cap),
            daily_remaining_display: format_count(cap.remaining),
        },
        StatusCode::OK,
    )
}

async fn room_page(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    addr: ClientAddr,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    let now = OffsetDateTime::now_utc();
    let verified = seat.view.level.base == BaseLevel::Verified;
    match seat_stage(&seat, now) {
        Stage::PendingPayment => match seat.partner {
            Partner::A => to_checkout(&token).into_response(),
            Partner::B => failure_page(Failure::NotFound),
        },
        Stage::Join { other_done } => render(
            JoinPage {
                token: token.to_hex(),
                other_done,
                verified,
                level_label: level_label(&seat.view.level),
                arrears_item: verified
                    .then(|| format_arrears_item(&seat.view.level.checks))
                    .flatten(),
            },
            StatusCode::OK,
        ),
        Stage::Input if verified => render_consent(&rooms, &token, &seat, addr, "/r/{token}").await,
        Stage::Input => input(&token, &seat),
        Stage::Waiting => waiting(&rooms, &token, &seat, now),
        Stage::Held => held(&rooms, &token, &seat).await,
        Stage::Opened => report(&rooms, &token, &seat, now).await,
        Stage::Expired => rooms.ended(&token, &seat).await,
    }
}

async fn input_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.view.level.base == BaseLevel::Verified {
        return to_consent(&token).into_response();
    }
    match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::Join { .. } | Stage::Input => input(&token, &seat),
        Stage::Expired => rooms.ended(&token, &seat).await,
        Stage::PendingPayment | Stage::Waiting | Stage::Held | Stage::Opened => {
            to_room(&token).into_response()
        }
    }
}

async fn consent_page(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    addr: ClientAddr,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.view.level.base != BaseLevel::Verified {
        return to_room(&token).into_response();
    }
    match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::PendingPayment => match seat.partner {
            Partner::A => to_checkout(&token).into_response(),
            Partner::B => failure_page(Failure::NotFound),
        },
        Stage::Expired => rooms.ended(&token, &seat).await,
        Stage::Join { other_done } if other_done => {
            render_consent(&rooms, &token, &seat, addr, "/r/{token}/consent").await
        }
        Stage::Join { .. } => to_room(&token).into_response(),
        Stage::Held if !seat.flagged => to_room(&token).into_response(),
        Stage::Input | Stage::Held => {
            render_consent(&rooms, &token, &seat, addr, "/r/{token}/consent").await
        }
        Stage::Waiting | Stage::Opened => to_room(&token).into_response(),
    }
}

async fn render_consent(
    rooms: &Rooms,
    token: &ParticipantToken,
    seat: &ParticipantSeat,
    addr: ClientAddr,
    route: &'static str,
) -> Response {
    if let Some(hit) = rooms.rate_limiter.peek_enclave_session(addr.bucket_ip()) {
        return page_limit_response(route, hit);
    }
    let attempts = match rooms.store.auth_attempts(seat.room_id, seat.partner).await {
        Ok(n) => n,
        Err(err) => return failure_page(err.into()),
    };
    let remaining = (MAX_AUTH_SESSIONS_PER_PARTNER - attempts).max(0);
    render(
        ConsentPage {
            token: token.to_hex(),
            arrears_item: format_arrears_item(&seat.view.level.checks),
            approvals_per_person: rooms.approvals_per_person,
            max_attempts: MAX_AUTH_SESSIONS_PER_PARTNER,
            remaining_attempts: remaining,
            limit_reached: attempts >= MAX_AUTH_SESSIONS_PER_PARTNER,
        },
        StatusCode::OK,
    )
}

#[derive(Deserialize)]
struct ReturnQuery {
    e: Option<String>,
}

async fn return_page(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    Query(query): Query<ReturnQuery>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.view.level.base != BaseLevel::Verified {
        return to_room(&token).into_response();
    }
    let now = OffsetDateTime::now_utc();
    let stage = seat_stage(&seat, now);
    match stage {
        Stage::PendingPayment => match seat.partner {
            Partner::A => return to_checkout(&token).into_response(),
            Partner::B => return failure_page(Failure::NotFound),
        },
        Stage::Expired => return rooms.ended(&token, &seat).await,
        Stage::Waiting | Stage::Opened | Stage::Join { other_done: false } => {
            return to_room(&token).into_response();
        }
        Stage::Held if !seat.flagged => return to_room(&token).into_response(),
        Stage::Join { other_done: true } | Stage::Input | Stage::Held => {}
    }
    let is_reverify = stage == Stage::Held;

    if let Some(raw_err) = query.e.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let reason = AuthFailReason::parse(raw_err).unwrap_or(AuthFailReason::ProviderError);
        let attempts = match rooms
            .store
            .record_auth_failed(seat.room_id, seat.partner, reason, now)
            .await
        {
            Ok(n) => n,
            Err(err) => return failure_page(err.into()),
        };
        let (error_title, error_body) = match reason {
            AuthFailReason::Cancelled => (
                "간편인증을 취소했어요",
                "인증을 마쳐야 리포트에 참여할 수 있어요.",
            ),
            AuthFailReason::Timeout => (
                "인증 시간이 지났어요",
                "휴대폰 승인 시간이 지나 인증이 취소됐어요.",
            ),
            AuthFailReason::SessionExpired => (
                "인증 세션이 끝났어요",
                "시간이 지나 간편인증을 처음부터 다시 시작해야 해요.",
            ),
            AuthFailReason::ProviderError => (
                "인증을 마치지 못했어요",
                "공공기관 응답을 불러오지 못했어요. 잠시 후 다시 시도해 주세요.",
            ),
        };
        let remaining = (MAX_AUTH_SESSIONS_PER_PARTNER - attempts).max(0);
        return render(
            ReturnPage {
                token: token.to_hex(),
                is_error: true,
                is_reverify,
                error_title,
                error_body,
                can_retry: attempts < MAX_AUTH_SESSIONS_PER_PARTNER,
                remaining_attempts: remaining,
                max_attempts: MAX_AUTH_SESSIONS_PER_PARTNER,
            },
            StatusCode::OK,
        );
    }

    render(
        ReturnPage {
            token: token.to_hex(),
            is_error: false,
            is_reverify,
            error_title: "",
            error_body: "",
            can_retry: false,
            remaining_attempts: 0,
            max_attempts: MAX_AUTH_SESSIONS_PER_PARTNER,
        },
        StatusCode::OK,
    )
}

async fn private_verified_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.view.level.base != BaseLevel::Verified {
        return to_room(&token).into_response();
    }
    let stage = seat_stage(&seat, OffsetDateTime::now_utc());
    let next = match stage {
        Stage::Opened => Next::Report,
        Stage::Held if seat.partner_hold == PartnerHold::Flagged => Next::Notice,
        Stage::Held => Next::Wait,
        Stage::Expired => return rooms.ended(&token, &seat).await,
        _ => return to_room(&token).into_response(),
    };
    render(
        PrivatePage {
            token: token.to_hex(),
            verified: true,
            checks_json: checks_json_for(&seat.view.level.checks),
            segment: String::new(),
            percentile: 0,
            top_percent: 0,
            rank_badge: "",
            rank_verdict: String::new(),
            deciles: Vec::new(),
            source: SourceView::Line(String::new()),
            published: false,
            next,
        },
        StatusCode::OK,
    )
}

fn input(token: &ParticipantToken, seat: &ParticipantSeat) -> Response {
    render(
        InputPage {
            token: token.to_hex(),
            partner_a: seat.partner == Partner::A,
            level: seat.view.level.to_string(),
            level_label: level_label(&seat.view.level),
        },
        StatusCode::OK,
    )
}

async fn invite_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.partner != Partner::A {
        return failure_page(Failure::NotFound);
    }
    let verified = seat.view.level.base == BaseLevel::Verified;
    let now = OffsetDateTime::now_utc();
    match seat_stage(&seat, now) {
        Stage::PendingPayment => to_checkout(&token).into_response(),
        Stage::Expired => rooms.ended(&token, &seat).await,
        Stage::Opened | Stage::Held => to_room(&token).into_response(),
        stage if verified && stage != Stage::Waiting => to_room(&token).into_response(),
        stage => {
            let alimtalk_subscribed = rooms
                .alimtalk
                .as_ref()
                .is_some_and(|q| q.has_subscription(seat.room_id, seat.partner, now));
            let mut resp = render(
                InvitePage {
                    token: token.to_hex(),
                    me_done: stage == Stage::Waiting,
                    verified,
                    level_label: level_label(&seat.view.level),
                    arrears_item: verified
                        .then(|| format_arrears_item(&seat.view.level.checks))
                        .flatten(),
                    kakao_js_key: rooms.kakao_js_key.clone(),
                    alimtalk_subscribed,
                },
                StatusCode::OK,
            );
            if rooms.kakao_js_key.is_some() {
                resp.headers_mut().insert(
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static(KAKAO_INVITE_CSP),
                );
            }
            resp
        }
    }
}

async fn report_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    let now = OffsetDateTime::now_utc();
    match seat_stage(&seat, now) {
        Stage::PendingPayment => to_room(&token).into_response(),
        Stage::Opened => report(&rooms, &token, &seat, now).await,
        Stage::Expired => rooms.ended(&token, &seat).await,
        Stage::Held => held(&rooms, &token, &seat).await,
        Stage::Join { .. } | Stage::Input | Stage::Waiting => waiting(&rooms, &token, &seat, now),
    }
}

fn waiting(
    rooms: &Rooms,
    token: &ParticipantToken,
    seat: &ParticipantSeat,
    now: OffsetDateTime,
) -> Response {
    let me_done = seat.view.sealed_by.contains(&seat.partner);
    let other_done = seat.view.sealed_by.contains(&seat.partner.other());
    let alimtalk_subscribed = rooms
        .alimtalk
        .as_ref()
        .is_some_and(|q| q.has_subscription(seat.room_id, seat.partner, now));
    render(
        WaitingPage {
            token: token.to_hex(),
            partner_a: seat.partner == Partner::A,
            verified: seat.view.level.base == BaseLevel::Verified,
            me_done,
            other_done,
            days_left: days_left(seat, now),
            alimtalk_subscribed,
        },
        StatusCode::OK,
    )
}

async fn held(rooms: &Rooms, token: &ParticipantToken, seat: &ParticipantSeat) -> Response {
    if seat.partner_hold == PartnerHold::Flagged {
        let attempts = match rooms.store.auth_attempts(seat.room_id, seat.partner).await {
            Ok(n) => n,
            Err(err) => return failure_page(err.into()),
        };
        let remaining = (MAX_AUTH_SESSIONS_PER_PARTNER - attempts).max(0);
        render(
            NoticePage {
                token: token.to_hex(),
                can_reverify: attempts < MAX_AUTH_SESSIONS_PER_PARTNER,
                remaining_attempts: remaining,
                max_attempts: MAX_AUTH_SESSIONS_PER_PARTNER,
            },
            StatusCode::OK,
        )
    } else {
        render(
            HoldPage {
                token: token.to_hex(),
            },
            StatusCode::OK,
        )
    }
}

async fn report(
    rooms: &Rooms,
    token: &ParticipantToken,
    seat: &ParticipantSeat,
    now: OffsetDateTime,
) -> Response {
    match rooms.store.read_report(seat.room_id, now).await {
        Ok(ReportRead::SelfTyped(shared)) => render(
            ReportPage {
                token: token.to_hex(),
                content: ReportContent::Active(Box::new(ReportView::self_typed(&shared))),
            },
            StatusCode::OK,
        ),
        Ok(ReportRead::Verified(verified)) => render(
            ReportPage {
                token: token.to_hex(),
                content: ReportContent::Active(Box::new(ReportView::verified(&verified))),
            },
            StatusCode::OK,
        ),
        Ok(ReportRead::TokenExpired) => render(
            ReportPage {
                token: token.to_hex(),
                content: ReportContent::TokenExpired,
            },
            StatusCode::GONE,
        ),
        Ok(ReportRead::Expired | ReportRead::Swept) => render(ExpiredPage, StatusCode::OK),
        Ok(ReportRead::Held) => held(rooms, token, seat).await,
        Ok(ReportRead::Waiting) => waiting(rooms, token, seat, now),
        Err(err) => {
            tracing::error!(error = %err, "report page failed");
            failure_page(Failure::Internal)
        }
    }
}

// ---- API ----

fn api_error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn api_failure(failure: Failure) -> Response {
    match failure {
        Failure::NotFound => api_error(StatusCode::NOT_FOUND, "not_found"),
        Failure::Internal => api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    level: Option<String>,
}

async fn create(State(rooms): State<Rooms>, addr: ClientAddr, body: Bytes) -> Response {
    let base = if body.is_empty() {
        BaseLevel::SelfTyped
    } else {
        let Ok(parsed) = serde_json::from_slice::<CreateBody>(&body) else {
            return api_error(StatusCode::BAD_REQUEST, "invalid_input");
        };
        match parsed.level.as_deref() {
            None => BaseLevel::SelfTyped,
            Some(raw) => match raw.parse::<BaseLevel>() {
                Ok(level) => level,
                Err(_) => return api_error(StatusCode::BAD_REQUEST, "invalid_level"),
            },
        }
    };
    let level = match base {
        BaseLevel::SelfTyped => VerificationLevel::self_typed(),
        BaseLevel::Verified => {
            if !rooms.store.supports_verified() {
                return api_error(StatusCode::SERVICE_UNAVAILABLE, "enclave_unavailable");
            }
            if let Err(hit) = rooms.rate_limiter.check_verified_room_cap() {
                return api_limit_response("/api/rooms", hit);
            }
            VerificationLevel::verified(rooms.verified_checks.iter().copied())
        }
    };
    if let Err(hit) = rooms.rate_limiter.check_room_create(addr.bucket_ip()) {
        return api_limit_response("/api/rooms", hit);
    }
    match rooms.store.create(&level).await {
        Ok(invite) => {
            let token_a = invite.token_a.to_hex();
            let mut payload = json!({
                "room_id": invite.room_id.0.to_string(),
                "token_a": token_a,
                "token_b": invite.token_b.to_hex(),
                "key": invite.key.to_hex(),
                "level": level.base.as_str(),
                "checks": level.check_names(),
            });
            if level.base == BaseLevel::Verified {
                payload["status"] = json!("PENDING_PAYMENT");
                payload["checkout_path"] = json!(format!("/r/{token_a}/checkout"));
            }
            (StatusCode::CREATED, Json(payload)).into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, "room create failed");
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

async fn status(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    let room_status = match rooms
        .store
        .seat_status(&token, OffsetDateTime::now_utc())
        .await
    {
        Ok(Some(status)) => status,
        Ok(None) => return api_failure(Failure::NotFound),
        Err(err) => return api_failure(err.into()),
    };
    let status = match room_status {
        RoomStatus::PendingPayment => "PENDING_PAYMENT",
        RoomStatus::Opened => "OPENED",
        RoomStatus::Held => "HELD",
        RoomStatus::Expired => "EXPIRED",
        RoomStatus::Created | RoomStatus::WaitingForPartner => "WAITING",
    };
    Json(json!({ "status": status })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthStartBody {
    consented: bool,
}

fn is_loopback_host(host: &str) -> bool {
    let (name, port) = if let Some(rest) = host.strip_prefix("[::1]") {
        match rest {
            "" => ("[::1]", None),
            r => match r.strip_prefix(':') {
                Some(p) => ("[::1]", Some(p)),
                None => return false,
            },
        }
    } else if let Some((h, p)) = host.split_once(':') {
        (h, Some(p))
    } else {
        (host, None)
    };
    let loopback_name =
        name == "127.0.0.1" || name == "[::1]" || name.eq_ignore_ascii_case("localhost");
    let valid_port = match port {
        None => true,
        Some(p) => {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && p.parse::<u16>().is_ok_and(|n| n > 0)
        }
    };
    loopback_name && valid_port
}

fn resolve_app_origin(rooms: &Rooms, headers: &HeaderMap) -> Option<String> {
    if let Some(origin) = rooms.public_origin.as_deref() {
        return Some(origin.trim_end_matches('/').to_owned());
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| is_loopback_host(h))?;
    Some(format!("http://{}", host.to_ascii_lowercase()))
}

struct PermitGuard<'a> {
    limiter: &'a RateLimiter,
    permit: Option<EnclavePermit>,
}

impl<'a> PermitGuard<'a> {
    fn new(limiter: &'a RateLimiter, permit: EnclavePermit) -> Self {
        Self {
            limiter,
            permit: Some(permit),
        }
    }

    fn disarm(&mut self) {
        self.permit = None;
    }
}

impl Drop for PermitGuard<'_> {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take() {
            self.limiter.release_enclave_session(permit);
        }
    }
}

async fn auth_start(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    addr: ClientAddr,
    headers: HeaderMap,
    body: Result<Json<AuthStartBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    if !body.consented {
        return api_error(StatusCode::BAD_REQUEST, "consent_required");
    }
    if seat.view.level.base != BaseLevel::Verified {
        return api_error(StatusCode::CONFLICT, "not_verified_room");
    }
    let now = OffsetDateTime::now_utc();
    match seat_stage(&seat, now) {
        Stage::PendingPayment => return api_error(StatusCode::CONFLICT, "payment_required"),
        Stage::Expired => return api_error(StatusCode::GONE, "expired"),
        Stage::Opened | Stage::Waiting => return api_error(StatusCode::CONFLICT, "closed"),
        Stage::Held if !seat.flagged => return api_error(StatusCode::CONFLICT, "closed"),
        Stage::Join { other_done: false } => return api_error(StatusCode::CONFLICT, "not_ready"),
        Stage::Join { other_done: true } | Stage::Input | Stage::Held => {}
    }
    let (Some(enclave), Some(enclave_origin)) =
        (rooms.enclave.as_ref(), rooms.enclave_origin.as_deref())
    else {
        return api_error(StatusCode::SERVICE_UNAVAILABLE, "enclave_unavailable");
    };
    let Some(app_origin) = resolve_app_origin(&rooms, &headers) else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_host");
    };
    let Some(level) = seat.view.level.to_enclave() else {
        return api_error(StatusCode::CONFLICT, "invalid_level");
    };
    if let Some(hit) = rooms.rate_limiter.peek_enclave_session(addr.bucket_ip()) {
        return api_limit_response("/api/r/{token}/auth/start", hit);
    }
    let reservation = match rooms
        .store
        .reserve_auth_started(seat.room_id, seat.partner, now)
        .await
    {
        Ok(Some(res)) => res,
        Ok(None) => return api_error(StatusCode::TOO_MANY_REQUESTS, "auth_limit_reached"),
        Err(err) => return room_error_response(err),
    };
    let mut permit_guard = match rooms.rate_limiter.acquire_enclave_session(addr.bucket_ip()) {
        Ok(permit) => PermitGuard::new(&rooms.rate_limiter, permit),
        Err(hit) => {
            if let Err(err) = rooms.store.release_auth_started(reservation.event_id).await {
                tracing::error!(error = %err, "releasing auth reservation failed");
            }
            return api_limit_response("/api/r/{token}/auth/start", hit);
        }
    };
    let ttl_anchor = seat.view.ttl_anchor();
    let room_expires_at = UnixSeconds((ttl_anchor + ROOM_TTL).unix_timestamp());
    let spec = SessionSpec {
        room_id: enclave::RoomId::from_bytes(*seat.room_id.0.as_bytes()),
        partner: seat.partner.to_enclave(),
        level,
        room_expires_at,
        room_anchor_at: Some(UnixSeconds(ttl_anchor.unix_timestamp())),
    };
    let return_url = format!("{app_origin}/r/{}/return", token.to_hex());
    let opened = match enclave
        .create_web_session(&spec, &return_url, rooms.approvals_per_person)
        .await
    {
        Ok(opened) => {
            permit_guard.disarm();
            opened
        }
        Err(err) => {
            drop(permit_guard);
            if let Err(rel_err) = rooms.store.release_auth_started(reservation.event_id).await {
                tracing::error!(error = %rel_err, "releasing failed auth reservation failed");
            }
            tracing::error!(error = %err, "enclave create_web_session failed");
            return api_error(StatusCode::BAD_GATEWAY, "enclave_unavailable");
        }
    };
    Json(json!({
        "redirect_url": format!("{enclave_origin}/s/{}", opened.session_id),
    }))
    .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitBody {
    key: String,
    level: Option<String>,
    input: Option<Value>,
    #[serde(alias = "token")]
    partner_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyBody {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReverifyBody {
    key: String,
    #[serde(alias = "token")]
    partner_token: String,
}

async fn submit(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    client: Client,
    body: Result<Json<SubmitBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::PendingPayment => return api_error(StatusCode::CONFLICT, "payment_required"),
        Stage::Waiting => return api_error(StatusCode::CONFLICT, "already_submitted"),
        Stage::Held | Stage::Opened => return api_error(StatusCode::CONFLICT, "closed"),
        Stage::Expired => return api_error(StatusCode::GONE, "expired"),
        Stage::Join { .. } | Stage::Input => {}
    }
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return api_error(StatusCode::FORBIDDEN, "wrong_key");
    };
    let submission = match (body.input, body.partner_token) {
        (Some(raw_input), None) => {
            let Some(raw_level) = body.level.as_deref() else {
                return api_error(StatusCode::BAD_REQUEST, "invalid_input");
            };
            let Some(level) = parse_level(raw_level) else {
                return api_error(StatusCode::CONFLICT, "level_mismatch");
            };
            let Ok(input) = PartnerInput::from_json(raw_input) else {
                return api_error(StatusCode::BAD_REQUEST, "invalid_input");
            };
            Submission::self_typed(level, input)
        }
        (None, Some(raw_token)) => {
            if let Some(raw_level) = body.level.as_deref()
                && parse_level(raw_level).is_none_or(|l| l.base != BaseLevel::Verified)
            {
                return api_error(StatusCode::CONFLICT, "level_mismatch");
            }
            if raw_token.is_empty() || raw_token.len() > MAX_TOKEN_BYTES {
                return api_error(StatusCode::BAD_REQUEST, "invalid_token");
            }
            Submission::verified(PartnerToken::from_wire(raw_token))
        }
        _ => return api_error(StatusCode::BAD_REQUEST, "invalid_input"),
    };

    let marks = Marks::of(&client, seat.room_id, &key);
    let outcome = match rooms
        .store
        .submit_with_marks(
            seat.room_id,
            seat.partner,
            &token,
            &key,
            &submission,
            Some(&marks),
        )
        .await
    {
        Ok(outcome) => outcome,
        Err(err) => return room_error_response(err),
    };

    if outcome.from == RoomStatus::WaitingForPartner && outcome.to == RoomStatus::WaitingForPartner
    {
        return api_error(StatusCode::CONFLICT, "already_submitted");
    }

    if outcome.to == RoomStatus::Opened
        && let Some(alimtalk) = rooms.alimtalk.as_ref()
    {
        alimtalk.notify_room_opened(seat.room_id).await;
    }

    match &submission {
        Submission::SelfTyped { input, .. } => {
            let private = match engine::private_result(input.engine(), &rooms.table) {
                Ok(private) => private,
                Err(_) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
            };
            let next = match (outcome.to, seat.partner) {
                (RoomStatus::Opened, _) => Next::Report,
                (_, Partner::A) => Next::Invite,
                (_, Partner::B) => Next::Wait,
            };
            render(private_page(&token, &private, next), StatusCode::OK)
        }
        Submission::Verified(_) => Json(json!({
            "from": outcome.from.as_str(),
            "to": outcome.to.as_str(),
        }))
        .into_response(),
    }
}

async fn disclose(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<KeyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    let Ok(Json(body)) = body else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::BAD_REQUEST, "invalid_input"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::FORBIDDEN, "wrong_key"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    match rooms.store.disclose_by_token(&token, &key).await {
        Ok(outcome) => {
            if outcome.to == RoomStatus::Opened
                && let Some(alimtalk) = rooms.alimtalk.as_ref()
                && let Ok(Some(seat)) = rooms.store.seat(&token).await
            {
                alimtalk.notify_room_opened(seat.room_id).await;
            }
            Json(json!({
                "from": outcome.from.as_str(),
                "to": outcome.to.as_str(),
            }))
            .into_response()
        }
        Err(err) => room_error_response(err),
    }
}

async fn reverify(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<ReverifyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    let Ok(Json(body)) = body else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::BAD_REQUEST, "invalid_input"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::FORBIDDEN, "wrong_key"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    if body.partner_token.is_empty() || body.partner_token.len() > MAX_TOKEN_BYTES {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::BAD_REQUEST, "invalid_token"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    }
    let partner_token = PartnerToken::from_wire(body.partner_token);
    match rooms
        .store
        .reverify_by_token(&token, &key, &partner_token)
        .await
    {
        Ok(outcome) => {
            if outcome.to == RoomStatus::Opened
                && let Some(alimtalk) = rooms.alimtalk.as_ref()
                && let Ok(Some(seat)) = rooms.store.seat(&token).await
            {
                alimtalk.notify_room_opened(seat.room_id).await;
            }
            Json(json!({
                "from": outcome.from.as_str(),
                "to": outcome.to.as_str(),
            }))
            .into_response()
        }
        Err(err) => room_error_response(err),
    }
}

async fn private_api(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<KeyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    let Ok(Json(body)) = body else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::BAD_REQUEST, "invalid_input"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return match rooms.check_participant_exists(&token).await {
            Ok(true) => api_error(StatusCode::FORBIDDEN, "wrong_key"),
            Ok(false) => api_failure(Failure::NotFound),
            Err(resp) => resp,
        };
    };
    match rooms
        .store
        .read_private_by_token(&token, &key, OffsetDateTime::now_utc())
        .await
    {
        Ok(notice) => {
            let failed_labels: Vec<&'static str> = notice
                .private
                .failed_checks
                .iter()
                .copied()
                .map(check_kind_label)
                .collect();
            Json(json!({
                "status": notice.status.as_str(),
                "flagged": !matches!(notice.partner_hold, PartnerHold::Clear),
                "disclosed": notice.partner_hold == PartnerHold::Disclosed,
                "private": notice.private,
                "failed_checks": notice.private.failed_checks,
                "failed_check_labels": failed_labels,
            }))
            .into_response()
        }
        Err(err) => room_error_response(err),
    }
}

async fn report_api(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    match rooms
        .store
        .read_report_by_token(&token, OffsetDateTime::now_utc())
        .await
    {
        Ok(ReportRead::Held) => Json(json!({ "status": "HELD" })).into_response(),
        Ok(ReportRead::SelfTyped(shared)) => Json(json!({
            "status": "OPENED",
            "report": shared,
        }))
        .into_response(),
        Ok(ReportRead::Verified(verified)) => verified_report_json(&verified),
        Ok(ReportRead::Waiting) => api_error(StatusCode::CONFLICT, "not_opened"),
        Ok(ReportRead::Expired) => api_error(StatusCode::GONE, "expired"),
        Ok(ReportRead::TokenExpired) => api_error(StatusCode::GONE, "token_expired"),
        Ok(ReportRead::Swept) => api_error(StatusCode::GONE, "retention_expired"),
        Err(err) => room_error_response(err),
    }
}

async fn report_refresh(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let Some(token) = ParticipantToken::parse(&token) else {
        return api_failure(Failure::NotFound);
    };
    match rooms
        .store
        .refresh_report_by_token(&token, OffsetDateTime::now_utc())
        .await
    {
        Ok(verified) => verified_report_json(&verified),
        Err(err) => room_error_response(err),
    }
}

fn verified_report_json(verified: &VerifiedReport) -> Response {
    let disclosed_labels: Vec<&'static str> = verified
        .disclosed_checks
        .iter()
        .copied()
        .map(check_kind_label)
        .collect();
    Json(json!({
        "status": "OPENED",
        "report_token": verified.report_token.as_str(),
        "report": verified.report,
        "disclosed_checks": verified.disclosed_checks,
        "disclosed_check_labels": disclosed_labels,
        "issued_at": verified.issued_at,
        "expires_at": verified.expires_at,
    }))
    .into_response()
}

fn private_page(token: &ParticipantToken, private: &PrivateResult, next: Next) -> PrivatePage {
    PrivatePage {
        token: token.to_hex(),
        verified: false,
        checks_json: "[]".to_owned(),
        segment: segment_label(&private.segment, private.method),
        percentile: private.percentile,
        top_percent: private.top_percent,
        rank_badge: percentile_badge(private.top_percent),
        rank_verdict: percentile_verdict(private.top_percent),
        deciles: build_deciles(private.percentile),
        source: SourceView::new(&private.source, private.citation.as_ref()),
        published: private.method == Method::PublishedScaled,
        next,
    }
}

fn parse_level(raw: &str) -> Option<VerificationLevel> {
    let mut parts = raw.split('+');
    let base = parts.next()?;
    let modules: Vec<String> = parts.map(str::to_owned).collect();
    VerificationLevel::from_names(base, &modules).ok()
}

fn room_error_response(err: RoomError) -> Response {
    let (status, code) = match &err {
        RoomError::UnknownToken => (StatusCode::NOT_FOUND, "not_found"),
        RoomError::WrongKey => (StatusCode::FORBIDDEN, "wrong_key"),
        RoomError::Expired | RoomError::Closed(RoomStatus::Expired) => {
            (StatusCode::GONE, "expired")
        }
        RoomError::RetentionExpired => (StatusCode::GONE, "retention_expired"),
        RoomError::NotReady => (StatusCode::CONFLICT, "not_ready"),
        RoomError::Closed(_) => (StatusCode::CONFLICT, "closed"),
        RoomError::RefreshLimitReached => (StatusCode::TOO_MANY_REQUESTS, "refresh_limit_reached"),
        RoomError::InvalidReportToken => {
            (StatusCode::INTERNAL_SERVER_ERROR, "invalid_report_token")
        }
        RoomError::Rejected(TransitionError::LevelMismatch { .. }) => {
            (StatusCode::CONFLICT, "level_mismatch")
        }
        RoomError::Rejected(TransitionError::NotAllowed {
            from: RoomStatus::WaitingForPartner,
            event: crate::rooms::state::EventKind::FirstSubmitted,
        }) => (StatusCode::CONFLICT, "already_submitted"),
        RoomError::Rejected(TransitionError::NotAllowed { .. }) => {
            (StatusCode::CONFLICT, "not_allowed")
        }
        RoomError::Rejected(TransitionError::InvalidCombineOutcome) => {
            (StatusCode::BAD_GATEWAY, "invalid_combine")
        }
        RoomError::Compute(ComputeError::NoSingleSegment | ComputeError::NoCoupleSegment) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "no_segment")
        }
        RoomError::Compute(ComputeError::InvalidToken) => {
            (StatusCode::BAD_REQUEST, "invalid_token")
        }
        RoomError::Compute(ComputeError::TokenExpired) => (StatusCode::GONE, "token_expired"),
        RoomError::Compute(
            ComputeError::TokenRoomMismatch | ComputeError::TokenPartnerMismatch,
        ) => (StatusCode::CONFLICT, "token_mismatch"),
        RoomError::Compute(ComputeError::EnclaveUnavailable) => {
            (StatusCode::SERVICE_UNAVAILABLE, "enclave_unavailable")
        }
        RoomError::Compute(ComputeError::TimedOut) => {
            (StatusCode::GATEWAY_TIMEOUT, "enclave_timeout")
        }
        RoomError::Compute(ComputeError::EnclaveRejected(_)) => {
            (StatusCode::BAD_GATEWAY, "enclave_rejected")
        }
        RoomError::Compute(ComputeError::EnclaveTransport) => {
            (StatusCode::BAD_GATEWAY, "enclave_transport")
        }
        RoomError::Input(_) => (StatusCode::BAD_REQUEST, "invalid_input"),
        RoomError::Compute(ComputeError::Other(_))
        | RoomError::Unreadable(_)
        | RoomError::Db(_) => {
            tracing::error!(error = %err, "room request failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    };
    tracing::info!(code, "room request refused");
    api_error(status, code)
}

// ---- static files ----

fn asset(body: &'static [u8], content_type: &'static str, cache: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        ],
        body,
    )
        .into_response()
}

async fn script() -> Response {
    asset(
        include_bytes!("../../static/room.js"),
        "text/javascript; charset=utf-8",
        "no-cache",
    )
}

async fn style() -> Response {
    asset(
        include_bytes!("../../static/room.css"),
        "text/css; charset=utf-8",
        "no-cache",
    )
}

async fn home_style() -> Response {
    asset(
        include_bytes!("../../static/home.css"),
        "text/css; charset=utf-8",
        "no-cache",
    )
}

async fn fairprove_logo() -> Response {
    asset(
        include_bytes!("../../static/fairprove-logo.jpg"),
        "image/jpeg",
        "public, max-age=604800",
    )
}

async fn fairprove_hero() -> Response {
    asset(
        include_bytes!("../../static/fairprove-hero.jpg"),
        "image/jpeg",
        "public, max-age=604800",
    )
}

async fn fairprove_pack() -> Response {
    asset(
        include_bytes!("../../static/fairprove-pack.jpg"),
        "image/jpeg",
        "public, max-age=604800",
    )
}

async fn fairprove_couple() -> Response {
    asset(
        include_bytes!("../../static/fairprove-couple.jpg"),
        "image/jpeg",
        "public, max-age=604800",
    )
}

async fn font() -> Response {
    asset(
        include_bytes!("../../static/PretendardVariable.woff2"),
        "font/woff2",
        "public, max-age=31536000, immutable",
    )
}

// ---- labels ----

fn segment_label(segment: &SegmentKey, method: Method) -> String {
    match (*segment, method) {
        (SegmentKey::Single { .. }, Method::PublishedScaled) => "1인 가구".to_owned(),
        (
            SegmentKey::Couple {
                householder_age_from: from,
                householder_age_to: to,
            },
            Method::PublishedScaled,
        ) => format!("가구주 {} 가구", age_band(from, to)),
        (
            SegmentKey::Single {
                sex,
                age_from,
                age_to,
            },
            Method::Microdata,
        ) => {
            let sex = match sex {
                Sex::Female => "여성",
                Sex::Male => "남성",
            };
            format!("{age_from}~{age_to}세 {sex} 1인 가구")
        }
        (
            SegmentKey::Couple {
                householder_age_from,
                householder_age_to,
            },
            Method::Microdata,
        ) => format!("가구주 {householder_age_from}~{householder_age_to}세 부부 가구"),
    }
}

fn age_band(from: u8, to: u8) -> String {
    match (from, to) {
        (..=20, _) => format!("{to}세 이하"),
        (_, 100..) => format!("{from}세 이상"),
        (f, t) if f % 10 == 0 && t == f + 9 => format!("{f}대"),
        (f, t) => format!("{f}~{t}세"),
    }
}

fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Growth => "GROWTH",
        Tier::Stable => "STABLE",
        Tier::Prime => "PRIME",
        Tier::Premier => "PREMIER",
    }
}

fn tier_range(tier: Tier) -> &'static str {
    match tier {
        Tier::Growth => "하위 40% 구간",
        Tier::Stable => "상위 31~60% 구간",
        Tier::Prime => "상위 11~30% 구간",
        Tier::Premier => "상위 10% 구간",
    }
}

fn tier_scale_range(tier: Tier) -> &'static str {
    match tier {
        Tier::Growth => "하위 40%",
        Tier::Stable => "31~60%",
        Tier::Prime => "11~30%",
        Tier::Premier => "상위 10%",
    }
}

fn tier_pop_share(tier: Tier) -> &'static str {
    match tier {
        Tier::Growth => "분포 40%",
        Tier::Stable => "분포 30%",
        Tier::Prime => "분포 20%",
        Tier::Premier => "분포 10%",
    }
}

const DECILE_LABELS: [&str; 10] = [
    "1분위", "2분위", "3분위", "4분위", "5분위", "6분위", "7분위", "8분위", "9분위", "10분위",
];

fn build_deciles(percentile: u8) -> Vec<DecileCol> {
    let current_idx = usize::from(percentile.min(99) / 10);
    DECILE_LABELS
        .into_iter()
        .enumerate()
        .map(|(i, label)| DecileCol {
            idx: i as u8,
            label,
            is_reached: i <= current_idx,
            is_current: i == current_idx,
            is_median_edge: i == 4,
        })
        .collect()
}

fn percentile_badge(top_percent: u8) -> &'static str {
    match top_percent {
        ..=10 => "상위 10%권",
        11..=25 => "상위 25%권",
        26..=50 => "중위 이상 상위권",
        _ => "자산 형성 구간",
    }
}

fn percentile_verdict(top_percent: u8) -> String {
    if top_percent <= 50 {
        format!(
            "비교 집단 100가구 중 앞에서 약 {top_percent}번째예요. 통계 중위선(50%)보다 높은 순자산 구간에 있어요."
        )
    } else {
        format!(
            "비교 집단 100가구 중 앞에서 약 {top_percent}번째예요. 통계 중위선(50%)을 향해 순자산을 형성하는 구간이에요."
        )
    }
}

const SAVINGS_DIST_LABELS: [&str; 8] =
    ["<0", "~100", "~200", "~300", "~500", "~700", "~1천", "1천+"];

fn money_band_index(band: &MoneyBand) -> usize {
    match (band.from().map(|w| w.0), band.to().map(|w| w.0)) {
        (None, _) => 0,
        (Some(f), _) if f < 1_000_000 => 1,
        (Some(f), _) if f < 2_000_000 => 2,
        (Some(f), _) if f < 3_000_000 => 3,
        (Some(f), _) if f < 5_000_000 => 4,
        (Some(f), _) if f < 7_000_000 => 5,
        (Some(f), _) if f < 10_000_000 => 6,
        (Some(_), _) => 7,
    }
}

fn build_savings_dist(mean: &MoneyBand, floor: Option<&MoneyBand>) -> Vec<SavingsDistCol> {
    let mean_idx = money_band_index(mean);
    let floor_idx = floor.map_or(mean_idx, money_band_index);
    let lo = mean_idx.min(floor_idx);
    let hi = mean_idx.max(floor_idx);
    SAVINGS_DIST_LABELS
        .into_iter()
        .enumerate()
        .map(|(i, label)| {
            let is_mean = i == mean_idx;
            let is_floor = floor.is_some() && i == floor_idx && floor_idx != mean_idx;
            let is_span = i >= lo && i <= hi;
            let tag = if is_mean && floor.is_some() && floor_idx == mean_idx {
                "평균·하방"
            } else if is_mean {
                "평균"
            } else if is_floor {
                "최소"
            } else {
                ""
            };
            SavingsDistCol {
                idx: i as u8,
                label,
                tag,
                is_mean,
                is_floor,
                is_span,
            }
        })
        .collect()
}

const RATE_SCALE_LABELS: [&str; 7] = ["<0%", "0~10", "10~20", "20~30", "30~40", "40~50", "50%+"];

fn percent_band_index(band: &PercentBand) -> usize {
    match (band.from_percent(), band.to_percent()) {
        (None, _) => 0,
        (Some(f), _) if f < 10 => 1,
        (Some(f), _) if f < 20 => 2,
        (Some(f), _) if f < 30 => 3,
        (Some(f), _) if f < 40 => 4,
        (Some(f), _) if f < 50 => 5,
        (Some(_), _) => 6,
    }
}

fn build_rate_cols(active_idx: usize) -> Vec<RateScaleCol> {
    RATE_SCALE_LABELS
        .into_iter()
        .enumerate()
        .map(|(i, label)| RateScaleCol {
            label,
            is_active: i == active_idx,
            is_avg_bench: i == 3,
        })
        .collect()
}

fn cashflow_svg_widths(rate_idx: usize) -> (u16, u16) {
    match rate_idx {
        0 => (320, 0),
        1 => (304, 16),
        2 => (272, 48),
        3 => (236, 84),
        4 => (208, 112),
        5 => (176, 144),
        _ => (140, 180),
    }
}

fn rate_badge_label(rate_idx: usize) -> &'static str {
    match rate_idx {
        0 => "지출 점검 구간",
        1 | 2 => "평균 대비 형성권",
        3 => "국내 평균권 (~27%)",
        4 => "평균 상회 안정권",
        _ => "상위 고저축 구조",
    }
}

fn rate_verdict_label(rate_idx: usize) -> &'static str {
    match rate_idx {
        0 => "합산 지출이 실수령액을 웃돌아 고정지출 구조 점검이 먼저 필요해요",
        1 => "국내 가구 평균 저축률(약 27%)보다 낮아 고정비 절감 여지를 함께 살펴보세요",
        2 => "국내 가구 평균 저축률(약 27%)을 향해 저축 비중을 넓혀 가는 구간이에요",
        3 => "국내 가구 평균 저축률(약 27%)과 맞닿아 있는 안정적인 합산 저축 구조예요",
        4 => "국내 가구 평균 저축률(약 27%)을 웃도는 탄탄한 합산 저축 구조예요",
        5 => "실수령액의 절반 가까이를 모으는 상위권 합산 저축 구조예요",
        _ => "실수령액의 절반 이상을 저축하는 최상위권 합산 현금흐름 구조예요",
    }
}

fn man(won: i64) -> String {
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

fn money_band(band: &MoneyBand) -> String {
    const NBSP: char = '\u{a0}';
    const BREAK: char = '\u{200b}';
    match (band.from(), band.to()) {
        (Some(from), Some(to)) if from.0 == 0 => format!("0~{BREAK}{}{NBSP}원", man(to.0)),
        (Some(from), Some(to)) => format!("{}~{BREAK}{}{NBSP}원", man(from.0), man(to.0)),
        (Some(from), None) => format!("{}{NBSP}원 이상", man(from.0)),
        (None, Some(to)) if to.0 == 0 => "0원 미만".to_owned(),
        (None, Some(to)) => format!("{}{NBSP}원 미만", man(to.0)),
        (None, None) => "알 수 없음".to_owned(),
    }
}

fn percent_band(band: &PercentBand) -> String {
    match (band.from_percent(), band.to_percent()) {
        (Some(from), Some(to)) => format!("{from}~{to}%"),
        (Some(from), None) => format!("{from}% 이상"),
        (None, Some(to)) => format!("{to}% 미만"),
        (None, None) => "알 수 없음".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn money(from: Option<i64>, to: Option<i64>) -> MoneyBand {
        serde_json::from_value(json!({ "from": from, "to": to })).unwrap()
    }

    fn percent(from: Option<i64>, to: Option<i64>) -> PercentBand {
        serde_json::from_value(json!({ "from_percent": from, "to_percent": to })).unwrap()
    }

    #[test]
    fn money_bands_read_in_man_won() {
        let plain = |band: MoneyBand| {
            money_band(&band)
                .replace(['\u{a0}'], " ")
                .replace('\u{200b}', "")
        };
        assert_eq!(
            plain(money(Some(3_000_000), Some(5_000_000))),
            "300만~500만 원"
        );
        assert_eq!(plain(money(Some(0), Some(1_000_000))), "0~100만 원");
        assert_eq!(plain(money(Some(10_000_000), None)), "1,000만 원 이상");
        assert_eq!(plain(money(None, Some(0))), "0원 미만");
    }

    #[test]
    fn percent_bands_read_as_ranges() {
        assert_eq!(percent_band(&percent(Some(40), Some(50))), "40~50%");
        assert_eq!(percent_band(&percent(Some(50), None)), "50% 이상");
        assert_eq!(percent_band(&percent(None, Some(0))), "0% 미만");
    }

    #[test]
    fn man_groups_thousands() {
        assert_eq!(man(123_456_780_000), "12,345,678만");
        assert_eq!(man(-5_000_000), "-500만");
    }

    #[test]
    fn tier_labels_match_the_engine_tiers() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/mdis/synthetic-table.json"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let table: PercentileTable = serde_json::from_str(&text).unwrap();
        let raw: Value = serde_json::from_str(&text).unwrap();
        let cutoffs: Vec<i64> = raw["segments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["household"] == "couple" && s["householder_age_from"] == 30)
            .map(|s| serde_json::from_value(s["cutoffs"].clone()).unwrap())
            .unwrap();
        let partner = |net: i64| -> engine::PartnerInput {
            serde_json::from_value(json!({
                "net_assets": net, "take_home_monthly": 3_000_000, "spending_monthly": 1_000_000,
                "sex": "female", "birth_year": 1994, "allowance_to_parents": "none",
                "rent_by_transfer": "none", "other_transfers": "none"
            }))
            .unwrap()
        };
        for reached in 0..=99usize {
            let net = if reached == 0 {
                cutoffs[0] - 1
            } else {
                cutoffs[reached - 1]
            };
            let report = engine::shared_report(&partner(net), &partner(0), &table).unwrap();
            let top = 100 - reached;
            let (lo, hi, label) = match report.tier {
                Tier::Growth => (61, 100, "하위 40% 구간"),
                Tier::Stable => (31, 60, "상위 31~60% 구간"),
                Tier::Prime => (11, 30, "상위 11~30% 구간"),
                Tier::Premier => (1, 10, "상위 10% 구간"),
            };
            assert!(
                (lo..=hi).contains(&top),
                "{reached} cutoffs reached gave {:?}",
                report.tier
            );
            assert_eq!(tier_range(report.tier), label);
        }
    }

    #[test]
    fn published_labels_name_no_sex_and_no_couple() {
        let single = SegmentKey::Single {
            sex: Sex::Female,
            age_from: 20,
            age_to: 120,
        };
        let couple = |from, to| SegmentKey::Couple {
            householder_age_from: from,
            householder_age_to: to,
        };
        let published = |key| segment_label(&key, Method::PublishedScaled);
        assert_eq!(published(single), "1인 가구");
        assert_eq!(published(couple(20, 29)), "가구주 29세 이하 가구");
        assert_eq!(published(couple(30, 39)), "가구주 30대 가구");
        assert_eq!(published(couple(60, 120)), "가구주 60세 이상 가구");
        assert_eq!(published(couple(30, 34)), "가구주 30~34세 가구");
        assert_eq!(
            segment_label(&couple(30, 34), Method::Microdata),
            "가구주 30~34세 부부 가구"
        );
        assert_eq!(
            segment_label(&single, Method::Microdata),
            "20~120세 여성 1인 가구"
        );
    }

    #[test]
    fn levels_parse_as_they_display() {
        let level = VerificationLevel::self_typed();
        assert_eq!(parse_level(&level.to_string()), Some(level));
        assert_eq!(
            parse_level("VERIFIED"),
            Some(VerificationLevel::verified([]))
        );
        assert_eq!(parse_level("UNKNOWN"), None);
        assert_eq!(parse_level(""), None);
    }

    #[test]
    fn permit_guard_releases_on_drop_and_keeps_when_disarmed() {
        let limiter = RateLimiter::new(2);
        let ip = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

        let permit = limiter.acquire_enclave_session(ip).unwrap();
        let guard = PermitGuard::new(&limiter, permit);
        assert_eq!(limiter.daily_cap_status().remaining, 1);
        drop(guard);
        assert_eq!(limiter.daily_cap_status().remaining, 2);

        let permit = limiter.acquire_enclave_session(ip).unwrap();
        let mut guard = PermitGuard::new(&limiter, permit);
        guard.disarm();
        drop(guard);
        assert_eq!(limiter.daily_cap_status().remaining, 1);
    }
}
