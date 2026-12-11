//! The couple calculator pages. The room key never reaches the server in a URL: room.js reads it
//! from the fragment and sends it in the submit body, and nothing here logs a body.

use std::sync::Arc;

use askama::Template;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use engine::{
    MoneyBand, PercentBand, PercentileTable, PrivateResult, SegmentKey, Sex, SharedReport, Tier,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::rooms::compute::MAX_INPUT_BYTES;
use crate::rooms::state::{BaseLevel, ROOM_TTL, TransitionError, is_overdue};
use crate::rooms::{
    ComputeError, EngineCompute, ParticipantToken, Partner, PartnerInput, RoomError, RoomId,
    RoomKey, RoomStatus, RoomStore, RoomView, VerificationLevel,
};

/// A submit body holds the key, the level, and one input, so a few kilobytes over the input cap.
const SUBMIT_BODY_LIMIT: usize = MAX_INPUT_BYTES + 4 * 1024;

/// The room store and the table the private result is read from. Both use the same table.
#[derive(Clone)]
pub struct Rooms {
    store: RoomStore,
    table: Arc<PercentileTable>,
}

impl Rooms {
    pub fn new(pool: PgPool, table: PercentileTable) -> Self {
        Self {
            store: RoomStore::new(pool, Arc::new(EngineCompute::new(table.clone()))),
            table: Arc::new(table),
        }
    }
}

pub fn routes(rooms: Rooms) -> Router {
    Router::new()
        .route("/", get(start))
        .route("/static/room.js", get(script))
        .route("/static/room.css", get(style))
        .route("/static/PretendardVariable.woff2", get(font))
        .route("/api/rooms", post(create))
        .route("/r/{token}", get(room_page))
        .route("/r/{token}/input", get(input_page))
        .route("/r/{token}/invite", get(invite_page))
        .route("/r/{token}/report", get(report_page))
        .route("/api/r/{token}/status", get(status))
        .route(
            "/api/r/{token}/submit",
            post(submit).layer(DefaultBodyLimit::max(SUBMIT_BODY_LIMIT)),
        )
        .with_state(rooms)
}

/// Where a partner stands in their room, which decides the page they see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Partner B has not submitted. `other_done` is whether A already has.
    Join {
        other_done: bool,
    },
    /// Partner A has not submitted.
    Input,
    /// This partner has submitted and the other has not.
    Waiting,
    Opened,
    Expired,
}

struct Seat {
    room_id: RoomId,
    partner: Partner,
    view: RoomView,
}

impl Seat {
    fn stage(&self, now: OffsetDateTime) -> Stage {
        let open = matches!(
            self.view.status,
            RoomStatus::Created | RoomStatus::WaitingForPartner
        );
        if self.view.status == RoomStatus::Expired
            || (open && is_overdue(self.view.created_at, now))
        {
            return Stage::Expired;
        }
        if self.view.status == RoomStatus::Opened {
            return Stage::Opened;
        }
        let other_done = self.view.sealed_by.is_some_and(|p| p != self.partner);
        match (self.view.sealed_by == Some(self.partner), self.partner) {
            (true, _) => Stage::Waiting,
            (false, Partner::A) => Stage::Input,
            (false, Partner::B) => Stage::Join { other_done },
        }
    }

    /// Whole days left before the room closes, counting a started day as one.
    fn days_left(&self, now: OffsetDateTime) -> i64 {
        let left = (self.view.created_at + ROOM_TTL - now).whole_seconds();
        ((left + 86_399) / 86_400).clamp(1, ROOM_TTL.whole_days())
    }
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

impl From<sqlx::Error> for Failure {
    fn from(err: sqlx::Error) -> Self {
        tracing::error!(error = %err, "room read failed");
        Failure::Internal
    }
}

impl Rooms {
    /// The seat a participant token holds. A malformed or unknown token is `NotFound`.
    async fn seat(&self, token: &str) -> Result<(ParticipantToken, Seat), Failure> {
        let token = ParticipantToken::parse(token).ok_or(Failure::NotFound)?;
        let row: Option<(Uuid, String)> =
            sqlx::query_as("SELECT room_id, partner FROM participants WHERE token_hash = $1")
                .bind(token.hash().as_bytes())
                .fetch_optional(self.store.pool())
                .await?;
        let (room_id, partner) = row.ok_or(Failure::NotFound)?;
        let partner: Partner = partner.parse().map_err(|_| Failure::Internal)?;
        let room_id = RoomId(room_id);
        let view = self.store.show(room_id).await?.ok_or(Failure::NotFound)?;
        Ok((
            token,
            Seat {
                room_id,
                partner,
                view,
            },
        ))
    }

    async fn shared_report(&self, room_id: RoomId) -> Result<SharedReport, Failure> {
        let report: Option<sqlx::types::Json<SharedReport>> =
            sqlx::query_scalar("SELECT shared_report FROM rooms WHERE id = $1")
                .bind(room_id.0)
                .fetch_one(self.store.pool())
                .await?;
        report.map(|r| r.0).ok_or(Failure::Internal)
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
    source: String,
    next: Next,
}

/// Where the private page sends its partner next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Partner A submitted first: invite B.
    Invite,
    /// The other partner has not submitted: wait.
    Wait,
    /// This submit opened the room.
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

/// The shared report as the page shows it. Every figure is a band from `SharedReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportView {
    segment: String,
    tier: &'static str,
    tier_range: &'static str,
    scale: Vec<ScaleStep>,
    savings: String,
    savings_rate: String,
    negative_savings: bool,
    source: String,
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
            segment: segment_label(&report.segment),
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
            source: report.source.clone(),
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

fn to_room(token: &ParticipantToken) -> Redirect {
    Redirect::to(&format!("/r/{}", token.to_hex()))
}

fn level_label(level: &VerificationLevel) -> &'static str {
    match level.base {
        BaseLevel::SelfTyped => "숫자 직접 입력",
    }
}

/// Any path no route matches.
pub async fn not_found() -> Response {
    failure_page(Failure::NotFound)
}

async fn start() -> Response {
    render(StartPage, StatusCode::OK)
}

/// `/r/<token>`: the page for wherever this partner stands.
async fn room_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    let now = OffsetDateTime::now_utc();
    match seat.stage(now) {
        Stage::Join { other_done } => render(
            JoinPage {
                token: token.to_hex(),
                other_done,
                level_label: level_label(&seat.view.level),
            },
            StatusCode::OK,
        ),
        Stage::Input => input(&token, &seat),
        Stage::Waiting => waiting(&token, &seat, now),
        Stage::Opened => report(&rooms, &token, &seat).await,
        Stage::Expired => render(ExpiredPage, StatusCode::OK),
    }
}

async fn input_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    match seat.stage(OffsetDateTime::now_utc()) {
        Stage::Join { .. } | Stage::Input => input(&token, &seat),
        Stage::Expired => render(ExpiredPage, StatusCode::OK),
        Stage::Waiting | Stage::Opened => to_room(&token).into_response(),
    }
}

fn input(token: &ParticipantToken, seat: &Seat) -> Response {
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

/// The invite screen. Only partner A has one: B's link is built in the browser from A's fragment.
async fn invite_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    if seat.partner != Partner::A {
        return failure_page(Failure::NotFound);
    }
    match seat.stage(OffsetDateTime::now_utc()) {
        Stage::Expired => render(ExpiredPage, StatusCode::OK),
        Stage::Opened => to_room(&token).into_response(),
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

/// The shared report, or the waiting page until both partners have submitted.
async fn report_page(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return failure_page(f),
    };
    let now = OffsetDateTime::now_utc();
    match seat.stage(now) {
        Stage::Opened => report(&rooms, &token, &seat).await,
        Stage::Expired => render(ExpiredPage, StatusCode::OK),
        Stage::Join { .. } | Stage::Input | Stage::Waiting => waiting(&token, &seat, now),
    }
}

fn waiting(token: &ParticipantToken, seat: &Seat, now: OffsetDateTime) -> Response {
    let me_done = seat.view.sealed_by == Some(seat.partner);
    render(
        WaitingPage {
            token: token.to_hex(),
            partner_a: seat.partner == Partner::A,
            me_done,
            other_done: seat.view.sealed_by.is_some() && !me_done,
            days_left: seat.days_left(now),
        },
        StatusCode::OK,
    )
}

async fn report(rooms: &Rooms, token: &ParticipantToken, seat: &Seat) -> Response {
    match rooms.shared_report(seat.room_id).await {
        Ok(shared) => render(
            ReportPage {
                token: token.to_hex(),
                view: ReportView::new(&shared),
            },
            StatusCode::OK,
        ),
        Err(f) => failure_page(f),
    }
}

// ---- API ----

/// A JSON error the page turns into a message. The code names no input value.
fn api_error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn api_failure(failure: Failure) -> Response {
    match failure {
        Failure::NotFound => api_error(StatusCode::NOT_FOUND, "not_found"),
        Failure::Internal => api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    }
}

/// Creates a room at the phase 0 level. The response carries the key once; it is never stored.
async fn create(State(rooms): State<Rooms>) -> Response {
    match rooms.store.create(&VerificationLevel::self_typed()).await {
        Ok(invite) => (
            StatusCode::CREATED,
            Json(json!({
                "token_a": invite.token_a.to_hex(),
                "token_b": invite.token_b.to_hex(),
                "key": invite.key.to_hex(),
            })),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(error = %err, "room create failed");
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

/// What the waiting page polls. It names the stage only.
async fn status(State(rooms): State<Rooms>, Path(token): Path<String>) -> Response {
    let (_, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    let status = match seat.stage(OffsetDateTime::now_utc()) {
        Stage::Opened => "OPENED",
        Stage::Expired => "EXPIRED",
        Stage::Join { .. } | Stage::Input | Stage::Waiting => "WAITING",
    };
    Json(json!({ "status": status })).into_response()
}

#[derive(Deserialize)]
struct SubmitBody {
    key: String,
    level: String,
    input: Value,
}

/// One partner's submit. On success it returns this partner's private result page, which is the
/// only time the percentile is sent: no GET route renders it.
async fn submit(
    State(rooms): State<Rooms>,
    Path(token): Path<String>,
    body: Result<Json<SubmitBody>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let (token, seat) = match rooms.seat(&token).await {
        Ok(found) => found,
        Err(f) => return api_failure(f),
    };
    // A partner who already submitted sees their result once; a second submit is refused rather
    // than replacing the sealed input and sending the percentile again.
    match seat.stage(OffsetDateTime::now_utc()) {
        Stage::Waiting => return api_error(StatusCode::CONFLICT, "already_submitted"),
        Stage::Opened => return api_error(StatusCode::CONFLICT, "closed"),
        Stage::Expired => return api_error(StatusCode::GONE, "expired"),
        Stage::Join { .. } | Stage::Input => {}
    }
    let Ok(Json(body)) = body else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let Some(key) = RoomKey::parse(&body.key) else {
        return api_error(StatusCode::FORBIDDEN, "wrong_key");
    };
    let Some(level) = parse_level(&body.level) else {
        return api_error(StatusCode::CONFLICT, "level_mismatch");
    };
    let Ok(input) = PartnerInput::from_json(body.input) else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };
    let outcome = match rooms
        .store
        .submit(seat.room_id, seat.partner, &token, &key, level, &input)
        .await
    {
        Ok(outcome) => outcome,
        Err(err) => return submit_error(err),
    };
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

fn private_page(token: &ParticipantToken, private: &PrivateResult, next: Next) -> PrivatePage {
    PrivatePage {
        token: token.to_hex(),
        segment: segment_label(&private.segment),
        percentile: private.percentile,
        top_percent: private.top_percent,
        source: private.source.clone(),
        next,
    }
}

/// "SELF_TYPED" or "SELF_TYPED+MODULE", as `VerificationLevel` displays itself.
fn parse_level(raw: &str) -> Option<VerificationLevel> {
    let mut parts = raw.split('+');
    let base = parts.next()?;
    let modules: Vec<String> = parts.map(str::to_owned).collect();
    VerificationLevel::from_names(base, &modules).ok()
}

fn submit_error(err: RoomError) -> Response {
    let (status, code) = match &err {
        RoomError::UnknownToken => (StatusCode::NOT_FOUND, "not_found"),
        RoomError::WrongKey => (StatusCode::FORBIDDEN, "wrong_key"),
        RoomError::Expired | RoomError::Closed(RoomStatus::Expired) => {
            (StatusCode::GONE, "expired")
        }
        RoomError::Closed(_) => (StatusCode::CONFLICT, "closed"),
        RoomError::Rejected(TransitionError::LevelMismatch { .. }) => {
            (StatusCode::CONFLICT, "level_mismatch")
        }
        RoomError::Rejected(TransitionError::NotAllowed { .. }) => (StatusCode::CONFLICT, "closed"),
        RoomError::Compute(ComputeError::NoSingleSegment | ComputeError::NoCoupleSegment) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "no_segment")
        }
        RoomError::Input(_) => (StatusCode::BAD_REQUEST, "invalid_input"),
        RoomError::Compute(ComputeError::Other(_))
        | RoomError::Unreadable(_)
        | RoomError::Db(_) => {
            tracing::error!(error = %err, "submit failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    };
    tracing::info!(code, "submit refused");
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

fn segment_label(segment: &SegmentKey) -> String {
    match *segment {
        SegmentKey::Single {
            sex,
            age_from,
            age_to,
        } => {
            let sex = match sex {
                Sex::Female => "여성",
                Sex::Male => "남성",
            };
            format!("{age_from}~{age_to}세 {sex} 1인 가구")
        }
        SegmentKey::Couple {
            householder_age_from,
            householder_age_to,
        } => format!("가구주 {householder_age_from}~{householder_age_to}세 부부 가구"),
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

/// The tier's place among couple households, as the engine's tier floors (40, 70, 90) set it.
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

/// A won amount in 만 원 with thousands separators, such as "1,000만". Band edges are whole 만 원.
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

/// A won band in 만 원. A line may break after "~" but never between a number and "원".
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
    fn levels_parse_as_they_display() {
        let level = VerificationLevel::self_typed();
        assert_eq!(parse_level(&level.to_string()), Some(level));
        assert_eq!(parse_level("VERIFIED"), None);
        assert_eq!(parse_level(""), None);
    }
}
