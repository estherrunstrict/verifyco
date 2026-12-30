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
pub const WEBHOOK_LIMIT_PER_IP: usize = 300;
pub const WEBHOOK_WINDOW: Duration = Duration::from_secs(60);

const PRUNE_START: usize = 4_096;
const MAX_ENTRIES: usize = 65_536;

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
    max_entries: usize,
    entries: HashMap<IpAddr, VecDeque<Instant>>,
    next_prune_at: usize,
}

impl WindowMap {
    fn new(max: usize, window: Duration) -> Self {
        Self::with_max_entries(max, window, MAX_ENTRIES)
    }

    fn with_max_entries(max: usize, window: Duration, max_entries: usize) -> Self {
        Self {
            max,
            window,
            max_entries,
            entries: HashMap::new(),
            next_prune_at: PRUNE_START.min(max_entries),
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
        if let Some(queue) = self.entries.get_mut(&ip) {
            return record_in_queue(queue, self.max, self.window, now);
        }
        if self.max == 0 || self.max_entries == 0 {
            return Err(ceil_secs(self.window));
        }
        if self.entries.len() >= self.max_entries {
            self.prune(now);
            if self.entries.len() >= self.max_entries {
                self.evict_one();
            }
        } else if self.entries.len() >= self.next_prune_at {
            self.prune(now);
        }
        let mut queue = VecDeque::with_capacity(1);
        queue.push_back(now);
        self.entries.insert(ip, queue);
        Ok(())
    }

    fn evict_one(&mut self) {
        let mut victim_non_limited: Option<(IpAddr, Instant)> = None;
        let mut victim_any: Option<(IpAddr, Instant)> = None;
        for (&ip, queue) in &self.entries {
            let Some(&last) = queue.back() else {
                self.entries.remove(&ip);
                return;
            };
            if queue.len() < self.max && victim_non_limited.is_none_or(|(_, best)| last < best) {
                victim_non_limited = Some((ip, last));
            }
            if victim_any.is_none_or(|(_, best)| last < best) {
                victim_any = Some((ip, last));
            }
        }
        if let Some((ip, _)) = victim_non_limited.or(victim_any) {
            self.entries.remove(&ip);
        }
    }

    fn release(&mut self, ip: IpAddr, at: Instant) {
        let remove = if let Some(queue) = self.entries.get_mut(&ip) {
            if let Some(pos) = queue.iter().rposition(|&ts| ts == at) {
                queue.remove(pos);
            }
            queue.is_empty()
        } else {
            false
        };
        if remove {
            self.entries.remove(&ip);
        }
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
        if self.entries.len() < PRUNE_START && self.entries.capacity() > PRUNE_START * 4 {
            self.entries.shrink_to(PRUNE_START);
        }
        let prune_floor = PRUNE_START.min(self.max_entries);
        self.next_prune_at = self
            .entries
            .len()
            .saturating_mul(2)
            .clamp(prune_floor, self.max_entries);
    }
}

fn record_in_queue(
    queue: &mut VecDeque<Instant>,
    max: usize,
    window: Duration,
    now: Instant,
) -> Result<(), u64> {
    while let Some(&front) = queue.front() {
        if now.saturating_duration_since(front) >= window {
            queue.pop_front();
        } else {
            break;
        }
    }
    if queue.len() >= max {
        let oldest = queue.front().copied().unwrap_or(now);
        let left = window.saturating_sub(now.saturating_duration_since(oldest));
        return Err(ceil_secs(left));
    }
    queue.push_back(now);
    Ok(())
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

    fn release(&mut self, permit_at: Instant, now: Instant) {
        self.reset_if_expired(now);
        if self.count > 0 && self.started_at.is_some_and(|started| permit_at >= started) {
            self.count -= 1;
            if self.count == 0 {
                self.started_at = None;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnclavePermit {
    ip: IpAddr,
    at: Instant,
}

struct EnclaveBuckets {
    sessions: WindowMap,
    daily: DailyCounter,
}

pub struct RateLimiter {
    room_creates: Mutex<WindowMap>,
    webhooks: Mutex<WindowMap>,
    enclave: Mutex<EnclaveBuckets>,
    clock: Clock,
}

impl RateLimiter {
    pub fn new(daily_cap: u64) -> Self {
        Self::with_clock(daily_cap, Arc::new(Instant::now))
    }

    pub fn with_clock(daily_cap: u64, clock: Clock) -> Self {
        Self {
            room_creates: Mutex::new(WindowMap::new(ROOM_CREATE_LIMIT, ROOM_CREATE_WINDOW)),
            webhooks: Mutex::new(WindowMap::new(WEBHOOK_LIMIT_PER_IP, WEBHOOK_WINDOW)),
            enclave: Mutex::new(EnclaveBuckets {
                sessions: WindowMap::new(ENCLAVE_SESSION_LIMIT_PER_IP, ENCLAVE_SESSION_WINDOW),
                daily: DailyCounter::new(daily_cap, ENCLAVE_SESSION_WINDOW),
            }),
            clock,
        }
    }

    pub fn check_webhook(&self, ip: IpAddr) -> Result<(), LimitHit> {
        let now = (self.clock)();
        let mut webhooks = self.webhooks.lock().unwrap_or_else(|e| e.into_inner());
        webhooks
            .check(ip, now)
            .map_err(|retry_after_secs| LimitHit {
                kind: LimitKind::Room,
                retry_after_secs,
            })
    }

    pub fn check_room_create(&self, ip: IpAddr) -> Result<(), LimitHit> {
        self.check_room_create_at(ip, (self.clock)())
    }

    pub fn check_room_create_at(&self, ip: IpAddr, now: Instant) -> Result<(), LimitHit> {
        let mut room_creates = self.room_creates.lock().unwrap_or_else(|e| e.into_inner());
        room_creates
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
        let mut enclave = self.enclave.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = enclave.daily.peek(now) {
            return Err(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        Ok(())
    }

    pub fn check_enclave_session(&self, ip: IpAddr) -> Result<(), LimitHit> {
        self.acquire_enclave_session(ip).map(|_| ())
    }

    pub fn check_enclave_session_at(&self, ip: IpAddr, now: Instant) -> Result<(), LimitHit> {
        self.acquire_enclave_session_at(ip, now).map(|_| ())
    }

    pub fn acquire_enclave_session(&self, ip: IpAddr) -> Result<EnclavePermit, LimitHit> {
        self.acquire_enclave_session_at(ip, (self.clock)())
    }

    pub fn acquire_enclave_session_at(
        &self,
        ip: IpAddr,
        now: Instant,
    ) -> Result<EnclavePermit, LimitHit> {
        let mut enclave = self.enclave.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = enclave.daily.peek(now) {
            return Err(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        enclave
            .sessions
            .check(ip, now)
            .map_err(|retry_after_secs| LimitHit {
                kind: LimitKind::Session,
                retry_after_secs,
            })?;
        enclave.daily.record(now);
        Ok(EnclavePermit { ip, at: now })
    }

    pub fn release_enclave_session(&self, permit: EnclavePermit) {
        let now = (self.clock)();
        let mut enclave = self.enclave.lock().unwrap_or_else(|e| e.into_inner());
        enclave.sessions.release(permit.ip, permit.at);
        enclave.daily.release(permit.at, now);
    }

    pub fn peek_enclave_session(&self, ip: IpAddr) -> Option<LimitHit> {
        self.peek_enclave_session_at(ip, (self.clock)())
    }

    pub fn peek_enclave_session_at(&self, ip: IpAddr, now: Instant) -> Option<LimitHit> {
        let mut enclave = self.enclave.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after_secs) = enclave.daily.peek(now) {
            return Some(LimitHit {
                kind: LimitKind::DailyCap,
                retry_after_secs,
            });
        }
        enclave
            .sessions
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
        let mut enclave = self.enclave.lock().unwrap_or_else(|e| e.into_inner());
        enclave.daily.status(now)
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
    icon_src: &'static str,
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
            icon_src: "/static/icon-lock.png",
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
            icon_src: "/static/icon-phone.png",
            heading: "오늘 간편인증 요청 한도에 도달했어요",
            body: "같은 네트워크에서 하루에 시작할 수 있는 간편인증 횟수를 모두 사용했어요. 잠시 후 또는 내일 다시 시도해 주세요.",
            note: Some("진행 중인 방의 상태는 그대로 유지돼요."),
            cta: "처음으로 돌아가기",
        },
        LimitKind::Room => LimitedPage {
            title: "잠시 후 다시 시도해 주세요",
            kind: kind.query_param(),
            icon_src: "/static/icon-scan.png",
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

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn ip(n: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0x0a00_0000 | n))
    }

    #[test]
    fn window_map_caps_entries_by_evicting_oldest_without_global_lockout() {
        let window = Duration::from_secs(60);
        let mut map = WindowMap::with_max_entries(2, window, 3);
        let start = Instant::now();

        assert_eq!(map.check(ip(1), start), Ok(()));
        assert_eq!(map.check(ip(2), start + Duration::from_secs(10)), Ok(()));
        assert_eq!(map.check(ip(2), start + Duration::from_secs(15)), Ok(()));
        assert_eq!(
            map.check(ip(2), start + Duration::from_secs(16)),
            Err(54),
            "ip(2) is actively rate-limited"
        );
        assert_eq!(map.check(ip(3), start + Duration::from_secs(20)), Ok(()));
        assert_eq!(map.entries.len(), 3);

        assert_eq!(
            map.check(ip(4), start + Duration::from_secs(25)),
            Ok(()),
            "new visitor must not face a global lockout"
        );
        assert_eq!(map.entries.len(), 3);
        assert!(!map.entries.contains_key(&ip(1)));
        assert!(map.check(ip(2), start + Duration::from_secs(26)).is_err());

        assert_eq!(map.check(ip(5), start + Duration::from_secs(30)), Ok(()));
        assert_eq!(map.entries.len(), 3);
        assert!(!map.entries.contains_key(&ip(3)));
        assert!(map.check(ip(2), start + Duration::from_secs(31)).is_err());
    }

    #[test]
    fn window_map_prunes_expired_entries_and_admits_new_ips() {
        let window = Duration::from_secs(60);
        let mut map = WindowMap::with_max_entries(2, window, 2);
        let start = Instant::now();

        assert_eq!(map.check(ip(1), start), Ok(()));
        assert_eq!(map.check(ip(2), start + Duration::from_secs(10)), Ok(()));
        assert_eq!(map.check(ip(3), start + Duration::from_secs(20)), Ok(()));
        assert_eq!(map.entries.len(), 2);
        assert!(!map.entries.contains_key(&ip(1)));

        assert_eq!(map.check(ip(4), start + Duration::from_secs(70)), Ok(()));
        assert_eq!(map.entries.len(), 2);
        assert!(!map.entries.contains_key(&ip(2)));
    }

    #[test]
    fn window_map_shrinks_capacity_after_spike_expires() {
        let window = Duration::from_secs(60);
        let mut map = WindowMap::with_max_entries(1, window, MAX_ENTRIES);
        let start = Instant::now();

        for i in 0..(PRUNE_START * 5) {
            assert_eq!(map.check(ip(i as u32), start), Ok(()));
        }
        assert!(map.entries.capacity() > PRUNE_START * 4);

        let after_expiry = start + window;
        assert_eq!(map.check(ip(999_999), after_expiry), Ok(()));
        map.prune(after_expiry + window);
        assert_eq!(map.entries.len(), 0);
        assert!(map.entries.capacity() <= PRUNE_START * 4);
    }
}
