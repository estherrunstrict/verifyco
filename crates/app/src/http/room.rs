//! The couple calculator pages and room JSON APIs. The room key never reaches the server in a
//! URL: room.js reads it from the fragment and sends it in a POST body, and nothing logs a body.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use askama::Template;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use enclave::PartnerToken;
use engine::{
    CheckKind, Citation, Method, MoneyBand, PercentBand, PercentileTable, PrivateResult,
    SegmentKey, Sex, SharedReport, Tier,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::enclave::EnclaveClient;
use crate::http::funnel::{Client, SubmitProbe};
use crate::rooms::compute::{MAX_INPUT_BYTES, MAX_TOKEN_BYTES};
use crate::rooms::state::{BaseLevel, ROOM_TTL, TransitionError, is_expirable, is_overdue};
use crate::rooms::{
    ComputeError, DispatchCompute, EngineCompute, ParticipantSeat, ParticipantToken, Partner,
    PartnerHold, PartnerInput, ReportRead, RoomError, RoomKey, RoomStatus, RoomStore, Submission,
    VerificationLevel, VerifiedReport, check_kind_label,
};

const SUBMIT_BODY_LIMIT: usize = MAX_INPUT_BYTES + 4 * 1024;
const KEY_BODY_LIMIT: usize = 2 * 1024;
const CREATE_BODY_LIMIT: usize = 2 * 1024;

#[derive(Clone)]
pub struct Rooms {
    store: RoomStore,
    table: Arc<PercentileTable>,
    verified_checks: Arc<BTreeSet<CheckKind>>,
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
        let compute = Arc::new(DispatchCompute::new(
            Arc::new(EngineCompute::new(table.clone())),
            enclave,
        ));
        Self {
            store: RoomStore::new(pool, compute),
            table: Arc::new(table),
            verified_checks: Arc::new(verified_checks),
        }
    }
}

pub fn routes(rooms: Rooms) -> Router {
    Router::new()
        .route("/", get(start))
        .route("/static/room.js", get(script))
        .route("/static/room.css", get(style))
        .route("/static/PretendardVariable.woff2", get(font))
        .route(
            "/api/rooms",
            post(create).layer(DefaultBodyLimit::max(CREATE_BODY_LIMIT)),
        )
        .route("/r/{token}", get(room_page))
        .route("/r/{token}/input", get(input_page))
        .route("/r/{token}/invite", get(invite_page))
        .route("/r/{token}/report", get(report_page))
        .route("/api/r/{token}/status", get(status))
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

/// Adds the request log, the not-found page, and the security headers to the whole app.
pub fn wrap(app: Router) -> Router {
    app.route_layer(middleware::from_fn(log_request))
        .fallback(not_found)
        .layer(middleware::map_response(security_headers))
}

async fn log_request(request: Request, next: middleware::Next) -> Response {
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "-".to_owned(), |p| p.as_str().to_owned());
    let started = Instant::now();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        route,
        status = response.status().as_u16(),
        ms = started.elapsed().as_secs_f64() * 1000.0,
        "request"
    );
    response
}

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; \
    img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; \
    frame-ancestors 'none'";

async fn security_headers(mut response: Response) -> Response {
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
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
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

    async fn ended(&self, seat: &ParticipantSeat) -> Response {
        if seat.view.status != RoomStatus::Expired
            && let Err(err) = self
                .store
                .expire_room(seat.room_id, OffsetDateTime::now_utc())
                .await
        {
            tracing::error!(error = %err, "expiring the room failed");
            return failure_page(Failure::Internal);
        }
        render(ExpiredPage, StatusCode::OK)
    }
}

// ---- pages ----

#[derive(Template)]
#[template(path = "start.html")]
struct StartPage;

#[derive(Template)]
#[template(path = "join.html")]
struct JoinPage {
    token: String,
    other_done: bool,
    level_label: &'static str,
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
    level_label: &'static str,
}

#[derive(Template)]
#[template(path = "waiting.html")]
struct WaitingPage {
    token: String,
    partner_a: bool,
    me_done: bool,
    other_done: bool,
    days_left: i64,
}

#[derive(Template)]
#[template(path = "private.html")]
struct PrivatePage {
    token: String,
    segment: String,
    percentile: u8,
    top_percent: u8,
    source: SourceView,
    published: bool,
    next: Next,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Invite,
    Wait,
    Report,
}

#[derive(Template)]
#[template(path = "report.html")]
struct ReportPage {
    token: String,
    view: ReportView,
}

#[derive(Template)]
#[template(path = "expired.html")]
struct ExpiredPage;

#[derive(Template)]
#[template(path = "missing.html")]
struct MissingPage;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportView {
    segment: String,
    tier: &'static str,
    tier_range: &'static str,
    scale: Vec<ScaleStep>,
    savings: String,
    savings_rate: String,
    negative_savings: bool,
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
    name: &'static str,
    range: &'static str,
    current: bool,
}

impl ReportView {
    fn new(report: &SharedReport) -> Self {
        Self {
            segment: segment_label(&report.segment, report.method),
            tier: tier_name(report.tier),
            tier_range: tier_range(report.tier),
            scale: [Tier::Growth, Tier::Stable, Tier::Prime, Tier::Premier]
                .into_iter()
                .map(|t| ScaleStep {
                    name: tier_name(t),
                    range: tier_scale_range(t),
                    current: t == report.tier,
                })
                .collect(),
            savings: money_band(&report.estimated_monthly_savings),
            savings_rate: percent_band(&report.estimated_savings_rate),
            negative_savings: report
                .estimated_monthly_savings
                .to()
                .is_some_and(|to| to.0 <= 0),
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

fn level_label(level: &VerificationLevel) -> &'static str {
    match level.base {
        BaseLevel::SelfTyped => "숫자 직접 입력",
        BaseLevel::Verified => "간편인증 리포트",
    }
}

async fn not_found() -> Response {
    failure_page(Failure::NotFound)
}

async fn start() -> Response {
    render(StartPage, StatusCode::OK)
}

async fn room_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    let now = OffsetDateTime::now_utc();
    match seat_stage(&seat, now) {
        Stage::PendingPayment => match seat.partner {
            Partner::A => to_checkout(&token).into_response(),
            Partner::B => failure_page(Failure::NotFound),
        },
        Stage::Join { other_done } => render(
            JoinPage {
                token: token.to_hex(),
                other_done,
                level_label: level_label(&seat.view.level),
            },
            StatusCode::OK,
        ),
        Stage::Input => input(&token, &seat),
        Stage::Waiting | Stage::Held => waiting(&token, &seat, now),
        Stage::Opened => report(&rooms, &token, &seat, now).await,
        Stage::Expired => rooms.ended(&seat).await,
    }
}

async fn input_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::Join { .. } | Stage::Input => input(&token, &seat),
        Stage::Expired => rooms.ended(&seat).await,
        Stage::PendingPayment | Stage::Waiting | Stage::Held | Stage::Opened => {
            to_room(&token).into_response()
        }
    }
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
    match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::PendingPayment => to_checkout(&token).into_response(),
        Stage::Expired => rooms.ended(&seat).await,
        Stage::Opened | Stage::Held => to_room(&token).into_response(),
        stage => render(
            InvitePage {
                token: token.to_hex(),
                me_done: stage == Stage::Waiting,
                level_label: level_label(&seat.view.level),
            },
            StatusCode::OK,
        ),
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
        Stage::Expired => rooms.ended(&seat).await,
        Stage::Join { .. } | Stage::Input | Stage::Waiting | Stage::Held => {
            waiting(&token, &seat, now)
        }
    }
}

fn waiting(token: &ParticipantToken, seat: &ParticipantSeat, now: OffsetDateTime) -> Response {
    let me_done = seat.view.sealed_by.contains(&seat.partner);
    let other_done = seat.view.sealed_by.contains(&seat.partner.other());
    render(
        WaitingPage {
            token: token.to_hex(),
            partner_a: seat.partner == Partner::A,
            me_done,
            other_done,
            days_left: days_left(seat, now),
        },
        StatusCode::OK,
    )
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
                view: ReportView::new(&shared),
            },
            StatusCode::OK,
        ),
        Ok(ReportRead::Verified(verified)) => render(
            ReportPage {
                token: token.to_hex(),
                view: ReportView::new(&verified.report),
            },
            StatusCode::OK,
        ),
        Ok(ReportRead::Expired | ReportRead::TokenExpired | ReportRead::Swept) => {
            render(ExpiredPage, StatusCode::OK)
        }
        Ok(ReportRead::Waiting | ReportRead::Held) => waiting(token, seat, now),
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

async fn create(State(rooms): State<Rooms>, body: Bytes) -> Response {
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
            VerificationLevel::verified(rooms.verified_checks.iter().copied())
        }
    };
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
    let (_, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let status = match seat_stage(&seat, OffsetDateTime::now_utc()) {
        Stage::PendingPayment => "PENDING_PAYMENT",
        Stage::Opened => "OPENED",
        Stage::Held => "HELD",
        Stage::Expired => "EXPIRED",
        Stage::Join { .. } | Stage::Input | Stage::Waiting => "WAITING",
    };
    Json(json!({ "status": status })).into_response()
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

    let probe = SubmitProbe::before(rooms.store.pool(), seat.room_id, &key, &client).await;
    let outcome = match rooms
        .store
        .submit(seat.room_id, seat.partner, &token, &key, &submission)
        .await
    {
        Ok(outcome) => outcome,
        Err(err) => return room_error_response(err),
    };
    probe.after(rooms.store.pool(), outcome).await;

    if outcome.from == RoomStatus::WaitingForPartner && outcome.to == RoomStatus::WaitingForPartner
    {
        return api_error(StatusCode::CONFLICT, "already_submitted");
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
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return api_error(StatusCode::FORBIDDEN, "wrong_key");
    };
    match rooms
        .store
        .disclose(seat.room_id, seat.partner, &token, &key)
        .await
    {
        Ok(outcome) => Json(json!({
            "from": outcome.from.as_str(),
            "to": outcome.to.as_str(),
        }))
        .into_response(),
        Err(err) => room_error_response(err),
    }
}

async fn reverify(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<ReverifyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return api_error(StatusCode::FORBIDDEN, "wrong_key");
    };
    if body.partner_token.is_empty() || body.partner_token.len() > MAX_TOKEN_BYTES {
        return api_error(StatusCode::BAD_REQUEST, "invalid_token");
    }
    let partner_token = PartnerToken::from_wire(body.partner_token);
    match rooms
        .store
        .reverify(seat.room_id, seat.partner, &token, &key, &partner_token)
        .await
    {
        Ok(outcome) => Json(json!({
            "from": outcome.from.as_str(),
            "to": outcome.to.as_str(),
        }))
        .into_response(),
        Err(err) => room_error_response(err),
    }
}

async fn private_api(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<KeyBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return api_error(StatusCode::FORBIDDEN, "wrong_key");
    };
    match rooms
        .store
        .read_private(
            seat.room_id,
            seat.partner,
            &token,
            &key,
            OffsetDateTime::now_utc(),
        )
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
    let (_, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    match rooms
        .store
        .read_report(seat.room_id, OffsetDateTime::now_utc())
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
    let (_, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    match rooms
        .store
        .refresh_report(seat.room_id, OffsetDateTime::now_utc())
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
        segment: segment_label(&private.segment, private.method),
        percentile: private.percentile,
        top_percent: private.top_percent,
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
}
