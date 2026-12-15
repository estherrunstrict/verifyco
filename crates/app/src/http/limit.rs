use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use askama::Template;
use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde_json::json;

pub const ROOM_CREATE_LIMIT: usize = 10;
pub const ROOM_CREATE_WINDOW: Duration = Duration::from_secs(60 * 60);
pub const ENCLAVE_SESSION_LIMIT_PER_IP: usize = 30;
pub const ENCLAVE_SESSION_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

const PRUNE_START: usize = 4_096;

pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    Room,
    Session,
    DailyCap,
}

impl LimitKind {
    pub fn from_query(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("cap") => Self::DailyCap,
            Some("session") => Self::Session,
            _ => Self::Room,
        }
    }

    pub fn query_param(self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::Session => "session",
            Self::DailyCap => "cap",
        }
    }

    pub fn error_code(self) -> &'static str {
        match self {
            Self::Room | Self::Session => "rate_limited",
            Self::DailyCap => "daily_cap_reached",
        }
    }

    pub fn limit_url(self) -> &'static str {
        match self {
            Self::Room => "/limited?kind=room",
            Self::Session => "/limited?kind=session",
            Self::DailyCap => "/limited?kind=cap",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitHit {
    pub kind: LimitKind,
    pub retry_after_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyCapStatus {
    pub cap: u64,
    pub remaining: u64,
}

impl DailyCapStatus {
    pub fn is_reached(self) -> bool {
        self.remaining == 0
    }
}

struct WindowMap {
    max: usize,
    window: Duration,
    entries: HashMap<IpAddr, VecDeque<Instant>>,
    next_prune_at: usize,
}

impl WindowMap {
    fn new(max: usize, window: Duration) -> Self {
        Self {
            max,
            window,
            entries: HashMap::new(),
            next_prune_at: PRUNE_START,
        }
    }

    fn peek(&self, ip: IpAddr, now: Instant) -> Option<u64> {
        let queue = self.entries.get(&ip)?;
        let active = queue
            .iter()
            .filter(|ts| now.saturating_duration_since(**ts) < self.window);
        let mut count = 0usize;
        let mut oldest = None;
        for ts in active {
            if oldest.is_none() {
                oldest = Some(*ts);
            }
            count += 1;
        }
        if count >= self.max {
            let earliest = oldest.unwrap_or(now);
            let left = self
                .window
                .saturating_sub(now.saturating_duration_since(earliest));
            Some(ceil_secs(left))
        } else {
            None
        }
    }

    fn check(&mut self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        if self.entries.len() >= self.next_prune_at {
            self.prune(now);
        }
        let queue = self.entries.entry(ip).or_default();
        while let Some(&front) = queue.front() {
            if now.saturating_duration_since(front) >= self.window {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= self.max {
            let oldest = queue.front().copied().unwrap_or(now);
            let left = self
                .window
                .saturating_sub(now.saturating_duration_since(oldest));
            return Err(ceil_secs(left));
        }
        queue.push_back(now);
        Ok(())
    }

    fn prune(&mut self, now: Instant) {
        let window = self.window;
        self.entries.retain(|_, queue| {
            while let Some(&front) = queue.front() {
                if now.saturating_duration_since(front) >= window {
                    queue.pop_front();
                } else {
                    break;
                }
            }
            !queue.is_empty()
        });
        self.next_prune_at = (self.entries.len().saturating_mul(2)).max(PRUNE_START);
    }
}

struct DailyCounter {
    cap: u64,
    window: Duration,
    started_at: Option<Instant>,
    count: u64,
}

impl DailyCounter {
    fn new(cap: u64, window: Duration) -> Self {
        Self {
            cap,
            window,
            started_at: None,
            count: 0,
        }
    }

    fn reset_if_expired(&mut self, now: Instant) {
        if let Some(started) = self.started_at
            && now.saturating_duration_since(started) >= self.window
        {
            self.started_at = None;
            self.count = 0;
        }
    }

    fn status(&mut self, now: Instant) -> DailyCapStatus {
        self.reset_if_expired(now);
        DailyCapStatus {
            cap: self.cap,
            remaining: self.cap.saturating_sub(self.count),
        }
    }

    fn peek(&mut self, now: Instant) -> Option<u64> {
        self.reset_if_expired(now);
        if self.cap == 0 {
            return Some(ceil_secs(self.window));
        }
        if self.count >= self.cap {
            let started = self.started_at.unwrap_or(now);
            let left = self
                .window
                .saturating_sub(now.saturating_duration_since(started));
            return Some(ceil_secs(left));
        }
        None
    }

    fn record(&mut self, now: Instant) {
        self.reset_if_expired(now);
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.count = self.count.saturating_add(1);
    }
}

struct Buckets {
    room_creates: WindowMap,
    enclave_sessions: WindowMap,
    daily_enclave: DailyCounter,
}

pub struct RateLimiter {
    buckets: Mutex<Buckets>,
    clock: Clock,
}

impl RateLimiter {
    pub fn new(daily_cap: u64) -> Self {
        Self::with_clock(daily_cap, Arc::new(Instant::now))
    }

    pub fn with_clock(daily_cap: u64, clock: Clock) -> Self {
        Self {
            buckets: Mutex::new(Buckets {
                room_creates: WindowMap::new(ROOM_CREATE_LIMIT, ROOM_CREATE_WINDOW),
                enclave_sessions: WindowMap::new(
                    ENCLAVE_SESSION_LIMIT_PER_IP,
                    ENCLAVE_SESSION_WINDOW,
                ),
                daily_enclave: DailyCounter::new(daily_cap, ENCLAVE_SESSION_WINDOW),
            }),
            clock,
        }
    }

    pub fn check_room_create(&self, ip: IpAddr) -> Result<(), LimitHit> {
        self.check_room_create_at(ip, (self.clock)())
    }

    pub fn check_room_create_at(&self, ip: IpAddr, now: Instant) -> Result<(), LimitHit> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets
            .room_creates
            .check(ip, now)
            .map_err(|retry_after_secs| LimitHit {
                kind: LimitKind::Room,
                retry_after_secs,
            })
    }

    pub fn check_verified_room_cap(&self) -> Result<(), LimitHit> {
        self.check_verified_room_cap_at((self.clock)())
    }

    pub fn check_verified_room_cap_at(&self, now: Instant) -> Result<(), LimitHit> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = buckets.daily_enclave.peek(now) {
            return Err(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        Ok(())
    }

    pub fn check_enclave_session(&self, ip: IpAddr) -> Result<(), LimitHit> {
        self.check_enclave_session_at(ip, (self.clock)())
    }

    pub fn check_enclave_session_at(&self, ip: IpAddr, now: Instant) -> Result<(), LimitHit> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = buckets.daily_enclave.peek(now) {
            return Err(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        buckets
            .enclave_sessions
            .check(ip, now)
            .map_err(|retry_after_secs| LimitHit {
                kind: LimitKind::Session,
                retry_after_secs,
            })?;
        buckets.daily_enclave.record(now);
        Ok(())
    }

    pub fn peek_enclave_session(&self, ip: IpAddr) -> Option<LimitHit> {
        self.peek_enclave_session_at(ip, (self.clock)())
    }

    pub fn peek_enclave_session_at(&self, ip: IpAddr, now: Instant) -> Option<LimitHit> {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = buckets.daily_enclave.peek(now) {
            return Some(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        buckets
            .enclave_sessions
            .peek(ip, now)
            .map(|retry_after_secs| LimitHit {
                kind: LimitKind::Session,
                retry_after_secs,
            })
    }

    pub fn daily_cap_status(&self) -> DailyCapStatus {
        self.daily_cap_status_at((self.clock)())
    }

    pub fn daily_cap_status_at(&self, now: Instant) -> DailyCapStatus {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        buckets.daily_enclave.status(now)
    }
}

fn ceil_secs(duration: Duration) -> u64 {
    let secs = duration.as_secs() + u64::from(duration.subsec_nanos() > 0);
    secs.max(1)
}

pub fn log_limit_hit(route: &str) {
    tracing::warn!("rate limited route={route}");
}

pub fn api_limit_response(route: &str, hit: LimitHit) -> Response {
    log_limit_hit(route);
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(json!({
            "error": hit.kind.error_code(),
            "retry_after": hit.retry_after_secs,
            "limit_url": hit.kind.limit_url(),
        })),
    )
        .into_response();
    attach_retry_after(&mut response, hit.retry_after_secs);
    response
}

pub fn page_limit_response(route: &str, hit: LimitHit) -> Response {
    log_limit_hit(route);
    render_limited_page(hit.kind, Some(hit.retry_after_secs))
}

#[derive(Template)]
#[template(path = "limited.html")]
struct LimitedPage {
    title: &'static str,
    kind: &'static str,
    icon_class: &'static str,
    icon_stroke: &'static str,
    heading: &'static str,
    body: &'static str,
    note: Option<&'static str>,
    cta: &'static str,
}

pub fn render_limited_page(kind: LimitKind, retry_after_secs: Option<u64>) -> Response {
    let page = match kind {
        LimitKind::DailyCap => LimitedPage {
            title: "오늘 접수 마감",
            kind: kind.query_param(),
            icon_class: "icon-amber",
            icon_stroke: "#9A4A12",
            heading: "오늘은 접수가 끝났어요",
            body: "오늘 준비된 간편인증 리포트 접수가 모두 마감됐어요. 내일 다시 이용할 수 있어요.",
            note: Some(
                "숫자를 직접 입력하는 무료 계산은 지금도 바로 이용할 수 있어요. 이미 결제한 방이 있다면 7일 동안 유지돼요.",
            ),
            cta: "무료 계산하러 가기",
        },
        LimitKind::Session => LimitedPage {
            title: "잠시 후 다시 시도해 주세요",
            kind: kind.query_param(),
            icon_class: "icon-amber",
            icon_stroke: "#9A4A12",
            heading: "오늘 간편인증 요청 한도에 도달했어요",
            body: "같은 네트워크에서 하루에 시작할 수 있는 간편인증 횟수를 모두 사용했어요. 잠시 후 또는 내일 다시 시도해 주세요.",
            note: Some("진행 중인 방의 상태는 그대로 유지돼요."),
            cta: "처음으로 돌아가기",
        },
        LimitKind::Room => LimitedPage {
            title: "잠시 후 다시 시도해 주세요",
            kind: kind.query_param(),
            icon_class: "icon-gray",
            icon_stroke: "#5A6270",
            heading: "잠시 후 다시 시도해 주세요",
            body: "짧은 시간에 방을 여러 번 만들어 잠시 쉬어가고 있어요. 잠시 후 다시 시도해 주세요.",
            note: None,
            cta: "처음으로 돌아가기",
        },
    };
    let mut response = match page.render() {
        Ok(html) => (StatusCode::TOO_MANY_REQUESTS, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "limited template failed");
            StatusCode::TOO_MANY_REQUESTS.into_response()
        }
    };
    if let Some(secs) = retry_after_secs {
        attach_retry_after(&mut response, secs);
    }
    response
}

fn attach_retry_after(response: &mut Response, secs: u64) {
    if let Ok(value) = HeaderValue::from_str(&secs.max(1).to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
}
