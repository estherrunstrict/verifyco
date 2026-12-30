//! CODEF public-sector `Provider` implementation running inside the enclave over `reqwest` + `rustls`.
//!
//! Credentials, OAuth tokens, pending identities, and raw HTTP response buffers are zeroed on drop
//! and never logged or written to disk (decision 3).

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::codef_products::{
    CodefOutcome, INCOME_TAX_CREDIT_PATH, LOCAL_TAX_CERT_PATH, NATIONAL_TAX_CERT_PATH,
    NHIS_PAYMENT_PATH, PROOF_INCOME_PATH, ParsedProofIncome, ParsedYearEndTax, RsaPublicKey,
    TwoWayInfo, WETAX_PAYMENT_CONFIRM_PATH, WETAX_PAYMENT_RESULT_PATH,
    build_income_tax_credit_body, build_local_tax_body, build_national_tax_body,
    build_nhis_payment_body, build_proof_income_body, build_two_way_continue_body,
    build_wetax_payment_body, parse_envelope, parse_local_tax_arrears, parse_national_tax_arrears,
    parse_national_tax_major_arrears, parse_nhis_payment, parse_proof_income, parse_wetax_housing,
    parse_year_end_tax, scrub_json_value,
};
use super::scrape::{ScrapeSignals, ScrapedArrears, ScrapedHousing, ScrapedSex, ScrapedYear};
use super::{
    AuthMethod, BoxFuture, CivilDate, Handle, Pending, Provider, ProviderError, Scrape, TaxYears,
};
use crate::keys::encode_hex;
use crate::secret::{Identity, Secret};
use crate::token::UnixSeconds;

pub const CODEF_SANDBOX_API_BASE: &str = "https://sandbox.codef.io";
pub const CODEF_DEMO_API_BASE: &str = "https://development.codef.io";
pub const CODEF_PROD_API_BASE: &str = "https://api.codef.io";
pub const CODEF_OAUTH_BASE: &str = "https://oauth.codef.io";

pub const DEFAULT_CODEF_TIMEOUT: Duration = Duration::from_secs(300);
pub const DEFAULT_CODEF_POLL_INTERVAL: Duration = Duration::from_millis(1_500);
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(60);
const MAX_PENDING_SESSIONS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodefEnv {
    Sandbox,
    Demo,
    Production,
}

impl CodefEnv {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sandbox" => Some(Self::Sandbox),
            "demo" | "development" => Some(Self::Demo),
            "production" | "prod" => Some(Self::Production),
            _ => None,
        }
    }

    pub fn default_api_base(self) -> &'static str {
        match self {
            Self::Sandbox => CODEF_SANDBOX_API_BASE,
            Self::Demo => CODEF_DEMO_API_BASE,
            Self::Production => CODEF_PROD_API_BASE,
        }
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct CodefCredentials {
    pub client_id: String,
    pub client_secret: String,
    pub public_key: String,
}

impl fmt::Debug for CodefCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodefCredentials(..)")
    }
}

#[derive(Clone)]
pub struct CodefConfig {
    pub env: CodefEnv,
    pub api_base: String,
    pub oauth_base: String,
    pub credentials: CodefCredentials,
    pub timeout: Duration,
    pub poll_interval: Duration,
    pub allow_masked_sandbox: bool,
    pub manual_confirm: bool,
    pub one_shot_hometax: bool,
    pub skip_tax_cert: bool,
    pub advisory_national_tax: bool,
    rsa_key: RsaPublicKey,
}

impl fmt::Debug for CodefConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodefConfig")
            .field("env", &self.env)
            .field("api_base", &self.api_base)
            .field("oauth_base", &self.oauth_base)
            .field("credentials", &"CodefCredentials(..)")
            .finish()
    }
}

impl CodefConfig {
    pub fn new(
        env: CodefEnv,
        credentials: CodefCredentials,
        api_base: Option<String>,
        oauth_base: Option<String>,
        is_production_runtime: bool,
    ) -> Result<Self, &'static str> {
        if credentials.client_id.trim().is_empty() {
            return Err("missing_codef_client_id");
        }
        if credentials.client_secret.trim().is_empty() {
            return Err("missing_codef_client_secret");
        }
        if credentials.public_key.trim().is_empty() {
            return Err("missing_codef_public_key");
        }
        let rsa_key = RsaPublicKey::from_spki_base64(&credentials.public_key)?;

        let api_base = api_base
            .map(|s| s.trim().trim_end_matches('/').to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| env.default_api_base().to_owned());
        let oauth_base = oauth_base
            .map(|s| s.trim().trim_end_matches('/').to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| CODEF_OAUTH_BASE.to_owned());

        if !(api_base.starts_with("https://") || api_base.starts_with("http://")) {
            return Err("invalid_codef_api_base");
        }
        if !(oauth_base.starts_with("https://") || oauth_base.starts_with("http://")) {
            return Err("invalid_codef_oauth_base");
        }

        if is_production_runtime {
            if env != CodefEnv::Production {
                return Err("non_prod_codef_env_in_production");
            }
            if !api_base.starts_with("https://") {
                return Err("insecure_codef_api_base_in_production");
            }
            if !oauth_base.starts_with("https://") {
                return Err("insecure_codef_oauth_base_in_production");
            }
        }

        Ok(Self {
            env,
            api_base,
            oauth_base,
            credentials,
            timeout: DEFAULT_CODEF_TIMEOUT,
            poll_interval: DEFAULT_CODEF_POLL_INTERVAL,
            allow_masked_sandbox: env == CodefEnv::Sandbox,
            manual_confirm: false,
            one_shot_hometax: false,
            skip_tax_cert: false,
            advisory_national_tax: false,
            rsa_key,
        })
    }

    pub fn from_env<F>(
        mut get: F,
        forced_env: Option<CodefEnv>,
        is_production_runtime: bool,
    ) -> Result<Self, &'static str>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let env = match forced_env {
            Some(env) => env,
            None => match get("CODEF_ENV") {
                Some(raw) if !raw.trim().is_empty() => {
                    CodefEnv::parse(&raw).ok_or("invalid_codef_env")?
                }
                _ if is_production_runtime => CodefEnv::Production,
                _ => CodefEnv::Sandbox,
            },
        };

        let client_id = match env {
            CodefEnv::Sandbox => get("CODEF_SANDBOX_CLIENT_ID")
                .filter(|v| !v.trim().is_empty())
                .or_else(|| get("CODEF_CLIENT_ID")),
            CodefEnv::Demo => get("CODEF_DEMO_CLIENT_ID")
                .filter(|v| !v.trim().is_empty())
                .or_else(|| get("CODEF_CLIENT_ID")),
            CodefEnv::Production => get("CODEF_CLIENT_ID"),
        }
        .unwrap_or_default();

        let client_secret = match env {
            CodefEnv::Sandbox => get("CODEF_SANDBOX_CLIENT_SECRET")
                .filter(|v| !v.trim().is_empty())
                .or_else(|| get("CODEF_CLIENT_SECRET")),
            CodefEnv::Demo => get("CODEF_DEMO_CLIENT_SECRET")
                .filter(|v| !v.trim().is_empty())
                .or_else(|| get("CODEF_CLIENT_SECRET")),
            CodefEnv::Production => get("CODEF_CLIENT_SECRET"),
        }
        .unwrap_or_default();

        let public_key = get("CODEF_PUBLIC_KEY").unwrap_or_default();
        let api_base = get("CODEF_API_BASE");
        let oauth_base = get("CODEF_OAUTH_BASE");

        Self::new(
            env,
            CodefCredentials {
                client_id,
                client_secret,
                public_key,
            },
            api_base,
            oauth_base,
            is_production_runtime,
        )
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_poll_interval(mut self, poll_interval: Duration) -> Self {
        self.poll_interval = poll_interval;
        self
    }

    pub fn with_allow_masked_sandbox(mut self, allow: bool) -> Self {
        self.allow_masked_sandbox = allow;
        self
    }

    pub fn with_manual_confirm(mut self, manual: bool) -> Self {
        self.manual_confirm = manual;
        self
    }

    pub fn with_one_shot_hometax(mut self, one_shot: bool) -> Self {
        self.one_shot_hometax = one_shot;
        self
    }

    pub fn with_skip_tax_cert(mut self, skip: bool) -> Self {
        self.skip_tax_cert = skip;
        self
    }

    pub fn with_advisory_national_tax(mut self, advisory: bool) -> Self {
        self.advisory_national_tax = advisory;
        self
    }
}

struct CachedToken {
    access_token: Zeroizing<String>,
    expires_at: Instant,
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default = "default_expires_in")]
    expires_in: u64,
}

fn default_expires_in() -> u64 {
    3600
}

/// Zero-PII live progress state for an in-flight 간편인증 session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepProgress {
    pub step: u8,
    pub total: u8,
    pub label: &'static str,
    /// `true` while sending an initial push or verifying a `simpleAuth="1"` signature with CODEF.
    pub checking: bool,
    /// Number of `simpleAuth="1"` checks in the current step that returned `CF-03002` (not yet signed).
    pub retry_count: u8,
}

struct QueuedOutcomeTask(Option<tokio::task::JoinHandle<Result<CodefOutcome, ProviderError>>>);

impl QueuedOutcomeTask {
    fn spawn<F>(fut: F) -> Self
    where
        F: std::future::Future<Output = Result<CodefOutcome, ProviderError>> + Send + 'static,
    {
        Self(Some(tokio::spawn(fut)))
    }

    fn is_finished(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(tokio::task::JoinHandle::is_finished)
    }

    async fn join(mut self) -> Result<CodefOutcome, ProviderError> {
        match self.0.take() {
            Some(h) => h.await.map_err(|_| ProviderError::Unavailable)?,
            None => Err(ProviderError::Unavailable),
        }
    }
}

impl Drop for QueuedOutcomeTask {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct PendingSession {
    identity: Secret<Identity>,
    #[zeroize(skip)]
    method: AuthMethod,
    batch_id: String,
    encrypted_identity: String,
    two_way: Option<TwoWayInfo>,
    prefetched_income: Option<ParsedProofIncome>,
    #[zeroize(skip)]
    created_at: Instant,
}

struct PendingCancel {
    path: &'static str,
    payload: Zeroizing<Vec<u8>>,
}

pub struct CodefProvider {
    config: CodefConfig,
    http: Client,
    token: AsyncMutex<Option<CachedToken>>,
    pending: Mutex<HashMap<Handle, PendingSession>>,
    confirm_notify: Arc<Notify>,
    confirm_by_handle: Mutex<HashMap<Handle, Arc<Notify>>>,
    cancel_by_handle: Mutex<HashMap<Handle, PendingCancel>>,
    progress: Mutex<HashMap<Handle, StepProgress>>,
    calls: Arc<AtomicU64>,
}

struct ProgressClear<'a> {
    provider: &'a CodefProvider,
    handle: Handle,
}

impl Drop for ProgressClear<'_> {
    fn drop(&mut self) {
        self.provider
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.handle);
        self.provider
            .confirm_by_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.handle);
        self.provider
            .cancel_by_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.handle);
    }
}

impl CodefProvider {
    pub fn new(config: CodefConfig) -> Result<Self, &'static str> {
        let req_timeout = if config.one_shot_hometax {
            config.timeout
        } else {
            HTTP_REQUEST_TIMEOUT
        };
        let http = Client::builder()
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(req_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "http_client_init_failed")?;
        Ok(Self {
            config,
            http,
            token: AsyncMutex::new(None),
            pending: Mutex::new(HashMap::new()),
            confirm_notify: Arc::new(Notify::new()),
            confirm_by_handle: Mutex::new(HashMap::new()),
            cancel_by_handle: Mutex::new(HashMap::new()),
            progress: Mutex::new(HashMap::new()),
            calls: Arc::new(AtomicU64::new(0)),
        })
    }

    /// Signals all waiting 2-way 간편인증 loops to check immediately.
    pub fn confirm_waiting(&self) {
        self.confirm_notify.notify_waiters();
        let handles: Vec<Arc<Notify>> = self
            .confirm_by_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for notify in handles {
            notify.notify_one();
        }
    }

    /// Signals a specific session handle's waiting 2-way 간편인증 loop after the user taps confirm.
    pub fn confirm_for(&self, handle_raw: Option<&str>) {
        if let Some(raw) = handle_raw
            && let Some(handle) = Handle::parse(raw)
        {
            let notify = self
                .confirm_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&handle)
                .cloned();
            if let Some(n) = notify {
                n.notify_one();
                return;
            }
        }
        self.confirm_waiting();
    }

    /// Explicitly closes an open CODEF 2-way transaction (`is2Way: true, simpleAuth: "0"`) when
    /// the user resets/switches auth apps so CODEF does not hold a 4m30s same-account lock.
    pub async fn cancel_for(&self, handle_raw: Option<&str>) {
        let entry = {
            let mut map = self
                .cancel_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(raw) = handle_raw
                && let Some(h) = Handle::parse(raw)
            {
                map.remove(&h)
            } else {
                let first_key = map.keys().next().cloned();
                first_key.and_then(|k| map.remove(&k))
            }
        };
        let Some(PendingCancel { path, payload }) = entry else {
            return;
        };
        let Ok(token) = self.bearer_token().await else {
            return;
        };
        let url = format!("{}{}", self.config.api_base, path);
        let debug_non_prod = cfg!(debug_assertions) && self.config.env != CodefEnv::Production;
        let _ = Self::post_product_raw(
            &self.http,
            &self.calls,
            &url,
            token,
            payload,
            ("cancel_2way", true, debug_non_prod),
        )
        .await;
    }

    fn set_pending_cancel(
        &self,
        handle: &Handle,
        path: &'static str,
        base: Value,
        tw: &TwoWayInfo,
    ) {
        let mut cancel_val = build_two_way_continue_body(base, tw, false);
        if let Ok(bytes) = serde_json::to_vec(&cancel_val) {
            let mut map = self
                .cancel_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map.len() < MAX_PENDING_SESSIONS || map.contains_key(handle) {
                map.insert(
                    handle.clone(),
                    PendingCancel {
                        path,
                        payload: Zeroizing::new(bytes),
                    },
                );
            }
        }
        scrub_json_value(&mut cancel_val);
    }

    fn clear_pending_cancel(&self, handle: &Handle) {
        self.cancel_by_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(handle);
    }

    /// Whether this provider runs in 2-push fact-only Hometax 간편인증 mode.
    pub fn is_one_shot_hometax(&self) -> bool {
        self.config.one_shot_hometax
    }

    /// Hometax `납세증명서(국세완납증명)` (`KR_PB_NT_083`) is officially closed every night
    /// from 22:00 to 06:00 KST (`CF-12041`), whereas `소득금액증명` and `연말정산간소화` stay open.
    /// Scoped to real HTTPS CODEF endpoints so local HTTP test harnesses run deterministically.
    fn is_hometax_tax_cert_night_window(&self) -> bool {
        if !self.config.api_base.starts_with("https://") {
            return false;
        }
        let kst_secs = UnixSeconds::now().0.saturating_add(9 * 3_600);
        let kst_hour = kst_secs.rem_euclid(86_400) / 3_600;
        !(6..22).contains(&kst_hour)
    }

    /// Zero-PII step progress `(step, total, korean_label)` for a specific provider handle.
    pub fn progress_for(&self, handle_raw: &str) -> Option<(u8, u8, &'static str)> {
        self.step_progress_for(handle_raw)
            .map(|p| (p.step, p.total, p.label))
    }

    /// Fallback zero-PII step progress when handle lookup is not yet attached.
    pub fn current_progress(&self) -> Option<(u8, u8, &'static str)> {
        self.current_step_progress()
            .map(|p| (p.step, p.total, p.label))
    }

    /// Detailed zero-PII step progress for a specific provider handle.
    pub fn step_progress_for(&self, handle_raw: &str) -> Option<StepProgress> {
        let handle = Handle::parse(handle_raw)?;
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&handle)
            .copied()
    }

    /// Fallback detailed zero-PII step progress when handle lookup is not yet attached.
    pub fn current_step_progress(&self) -> Option<StepProgress> {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .next()
            .copied()
    }

    fn set_progress(
        &self,
        handle: &Handle,
        step: u8,
        total: u8,
        label: &'static str,
        checking: bool,
    ) {
        let step_changed = {
            let mut map = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
            let changed = map.get(handle).is_none_or(|prev| prev.step != step);
            if map.len() < MAX_PENDING_SESSIONS || map.contains_key(handle) {
                map.insert(
                    handle.clone(),
                    StepProgress {
                        step,
                        total,
                        label,
                        checking,
                        retry_count: 0,
                    },
                );
            }
            changed
        };
        if step_changed {
            let mut cmap = self
                .confirm_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cmap.len() < MAX_PENDING_SESSIONS || cmap.contains_key(handle) {
                cmap.insert(handle.clone(), Arc::new(Notify::new()));
            }
        }
    }

    fn stagger_delay(&self) -> Duration {
        if self.config.poll_interval < DEFAULT_CODEF_POLL_INTERVAL {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(600)
        }
    }

    fn queued_settle_delay(&self) -> Duration {
        if self.config.poll_interval < DEFAULT_CODEF_POLL_INTERVAL {
            self.config.poll_interval
        } else {
            Duration::from_millis(300)
        }
    }

    async fn wait_two_way_slot(&self, handle: &Handle, _step: u8, attempt: usize) {
        let notify = {
            let mut cmap = self
                .confirm_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(existing) = cmap.get(handle) {
                Arc::clone(existing)
            } else {
                let fresh = Arc::new(Notify::new());
                if cmap.len() < MAX_PENDING_SESSIONS {
                    cmap.insert(handle.clone(), Arc::clone(&fresh));
                }
                fresh
            }
        };
        {
            let mut pmap = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(p) = pmap.get_mut(handle) {
                p.checking = false;
                p.retry_count = attempt.min(u8::MAX as usize) as u8;
            }
        }

        if self.config.manual_confirm {
            tokio::select! {
                () = notify.notified() => {}
                () = self.confirm_notify.notified() => {}
            }
        } else if self.config.poll_interval >= DEFAULT_CODEF_POLL_INTERVAL {
            // Hometax allows only 2 unapproved `simpleAuth="1"` retries before permanently
            // terminating the transaction with `CF-12872`. Never auto-poll every 1.5s before
            // the user finishes biometric/PIN signing in KakaoTalk/Naver/PASS; wait for the user's
            // explicit confirmation signal (with a single late safety check before 2-way expiry).
            tokio::select! {
                () = notify.notified() => {}
                () = self.confirm_notify.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(165)) => {}
            }
        } else if attempt > 0 {
            tokio::time::sleep(self.config.poll_interval).await;
        }

        {
            let mut cmap = self
                .confirm_by_handle
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cmap.contains_key(handle) {
                cmap.insert(handle.clone(), Arc::new(Notify::new()));
            }
        }
        {
            let mut pmap = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(p) = pmap.get_mut(handle) {
                p.checking = true;
            }
        }
        self.clear_pending_cancel(handle);
    }

    /// Total number of CODEF product HTTP calls issued by this provider instance.
    pub fn call_count(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }

    fn pending_guard(&self) -> MutexGuard<'_, HashMap<Handle, PendingSession>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn random_hex_16() -> String {
        let mut bytes = [0u8; 16];
        rand::fill(&mut bytes);
        encode_hex(&bytes)
    }

    fn clone_identity(identity: &Secret<Identity>) -> Secret<Identity> {
        let inner = identity.expose();
        Secret::new(Identity {
            name: inner.name.clone(),
            birth_date: inner.birth_date,
            phone: inner.phone.clone(),
            rrn_back: inner.rrn_back.clone(),
            include_wetax: inner.include_wetax,
            carrier: inner.carrier,
        })
    }

    fn should_run_wetax(identity: &Identity) -> bool {
        identity.include_wetax && Self::has_valid_rrn_back(identity)
    }

    fn has_valid_rrn_back(identity: &Identity) -> bool {
        identity.rrn_back.len() == 7 && identity.rrn_back.bytes().all(|b| b.is_ascii_digit())
    }

    fn sex_from_rrn_back(identity: &Identity) -> Option<ScrapedSex> {
        match identity.rrn_back.as_bytes().first()? {
            b'1' | b'3' | b'5' | b'7' | b'9' => Some(ScrapedSex::Male),
            b'2' | b'4' | b'6' | b'8' | b'0' => Some(ScrapedSex::Female),
            _ => None,
        }
    }

    async fn bearer_token(&self) -> Result<Zeroizing<String>, ProviderError> {
        let mut guard = self.token.lock().await;
        let now = Instant::now();
        if let Some(cached) = guard.as_ref()
            && now + TOKEN_REFRESH_MARGIN < cached.expires_at
        {
            return Ok(cached.access_token.clone());
        }

        let url = format!("{}/oauth/token", self.config.oauth_base);
        let resp = self
            .http
            .post(&url)
            .basic_auth(
                &self.config.credentials.client_id,
                Some(&self.config.credentials.client_secret),
            )
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("grant_type=client_credentials&scope=read")
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;

        if !resp.status().is_success() {
            return Err(ProviderError::Unavailable);
        }

        let raw = Zeroizing::new(
            resp.bytes()
                .await
                .map_err(|_| ProviderError::Unavailable)?
                .to_vec(),
        );
        let parsed: OAuthTokenResponse = serde_json::from_slice(&raw)
            .map_err(|_| ProviderError::Malformed { field: "oauth" })?;
        drop(raw);

        if parsed.access_token.is_empty() {
            return Err(ProviderError::Malformed { field: "oauth" });
        }
        let access_token = Zeroizing::new(parsed.access_token);
        let ttl = Duration::from_secs(parsed.expires_in.max(120));
        *guard = Some(CachedToken {
            access_token: access_token.clone(),
            expires_at: Instant::now() + ttl,
        });
        Ok(access_token)
    }

    async fn post_product_raw(
        http: &Client,
        calls: &AtomicU64,
        url: &str,
        token: Zeroizing<String>,
        payload: Zeroizing<Vec<u8>>,
        meta: (&'static str, bool, bool),
    ) -> Result<CodefOutcome, ProviderError> {
        let (field, is_2way, debug_non_prod) = meta;
        calls.fetch_add(1, Ordering::Relaxed);
        let resp = http
            .post(url)
            .bearer_auth(token.as_str())
            .header("Content-Type", "application/json")
            .body(payload.to_vec())
            .send()
            .await
            .map_err(|_| ProviderError::Unavailable)?;
        drop(payload);
        drop(token);

        if !resp.status().is_success() {
            return Err(ProviderError::Unavailable);
        }

        let raw = Zeroizing::new(
            resp.bytes()
                .await
                .map_err(|_| ProviderError::Unavailable)?
                .to_vec(),
        );
        let outcome = parse_envelope(raw, field);
        if debug_non_prod {
            let status = match &outcome {
                Ok(CodefOutcome::Ok(_)) => "ok",
                Ok(CodefOutcome::TwoWay(_)) => "two_way(CF-03002)",
                Ok(CodefOutcome::RetryableNotSigned) => "retryable_not_signed",
                Err(ProviderError::Cancelled) => "cancelled",
                Err(ProviderError::TimedOut) => "timed_out",
                Err(ProviderError::NotFound) => "not_found",
                Err(ProviderError::ServiceHours) => "service_hours",
                Err(ProviderError::Unavailable) => "unavailable",
                Err(ProviderError::Malformed { .. }) => "malformed",
            };
            eprintln!("codef-debug: {field} is_2way={is_2way} -> {status}");
        }
        outcome
    }

    async fn post_product(
        &self,
        path: &str,
        body: &Value,
        field: &'static str,
    ) -> Result<CodefOutcome, ProviderError> {
        let token = self.bearer_token().await?;
        let url = format!("{}{}", self.config.api_base, path);
        let payload = Zeroizing::new(
            serde_json::to_vec(body).map_err(|_| ProviderError::Malformed { field })?,
        );
        let is_2way = body.get("is2Way").and_then(Value::as_bool).unwrap_or(false);
        let debug_non_prod = cfg!(debug_assertions) && self.config.env != CodefEnv::Production;
        Self::post_product_raw(
            &self.http,
            &self.calls,
            &url,
            token,
            payload,
            (field, is_2way, debug_non_prod),
        )
        .await
    }

    async fn start_inner(
        &self,
        identity: &Secret<Identity>,
        method: AuthMethod,
    ) -> Result<Pending, ProviderError> {
        let inner = identity.expose();
        if inner.name.trim().is_empty() || inner.phone.trim().is_empty() {
            return Err(ProviderError::NotFound);
        }

        let birth = Zeroizing::new(format!(
            "{:04}{:02}{:02}",
            inner.birth_date.year, inner.birth_date.month, inner.birth_date.day
        ));
        let encrypted_identity = self
            .config
            .rsa_key
            .encrypt_pkcs1v15_base64(birth.as_bytes())?;
        drop(birth);

        let batch_id = format!("vc-{}", Self::random_hex_16());
        let today = CivilDate::from_unix_korea(UnixSeconds::now().0);
        let default_years = TaxYears::last_three(today);
        let sandbox_enc =
            (self.config.env == CodefEnv::Sandbox).then_some(encrypted_identity.as_str());
        let mut body =
            build_proof_income_body(inner, method, &batch_id, default_years, sandbox_enc);

        if cfg!(debug_assertions) && self.config.env != CodefEnv::Production {
            let login_kind = if Self::has_valid_rrn_back(inner) {
                "6(non-member-13)"
            } else {
                "5(member-8)"
            };
            eprintln!("codef-debug: start_auth method={method:?} loginType={login_kind}");
        }

        // Send ONLY the clean single `proof_income` request on initial start so zero concurrent
        // Hometax request interferes while Hometax OACX dispatches Push 1 to Kakao/Toss/Naver/PASS.
        let outcome = self
            .post_product(PROOF_INCOME_PATH, &body, "proof_income")
            .await;
        scrub_json_value(&mut body);
        drop(body);
        let outcome = outcome?;

        let (two_way, prefetched_income) = match outcome {
            CodefOutcome::TwoWay(info) => (Some(info), None),
            CodefOutcome::Ok(data) => {
                let parsed =
                    parse_proof_income(data, default_years, self.config.allow_masked_sandbox)?;
                (None, Some(parsed))
            }
            CodefOutcome::RetryableNotSigned => return Err(ProviderError::Unavailable),
        };

        let handle = Handle::new(format!("codef-{}", Self::random_hex_16()));
        let waiting_for_push1 = two_way.is_some();
        let session = PendingSession {
            identity: Self::clone_identity(identity),
            method,
            batch_id,
            encrypted_identity,
            two_way,
            prefetched_income,
            created_at: Instant::now(),
        };

        let mut map = self.pending_guard();
        if map.len() >= MAX_PENDING_SESSIONS {
            let cutoff = self.config.timeout + Duration::from_secs(60);
            map.retain(|_, s| s.created_at.elapsed() < cutoff);
            if map.len() >= MAX_PENDING_SESSIONS {
                return Err(ProviderError::Unavailable);
            }
        }
        map.insert(handle.clone(), session);
        if self.config.one_shot_hometax {
            let total_steps = if Self::should_run_wetax(identity.expose()) {
                3
            } else {
                2
            };
            let skip_tax = self.config.skip_tax_cert || self.is_hometax_tax_cert_night_window();
            let label = if skip_tax {
                "1단계 · 홈택스 소득금액증명 (최근 3년)"
            } else {
                "1단계 · 홈택스 소득 3개년 · 납세증명"
            };
            self.set_progress(&handle, 1, total_steps, label, !waiting_for_push1);
        } else {
            let total_steps = if Self::should_run_wetax(identity.expose()) {
                8
            } else {
                7
            };
            self.set_progress(
                &handle,
                1,
                total_steps,
                "홈택스 소득금액증명 (3개년)",
                !waiting_for_push1,
            );
        }
        Ok(Pending::new(handle))
    }

    async fn fetch_inner(
        &self,
        pending: Pending,
        years: TaxYears,
    ) -> Result<Scrape, ProviderError> {
        let handle = pending.handle().clone();
        let _clear = ProgressClear {
            provider: self,
            handle: handle.clone(),
        };
        let mut session = self
            .pending_guard()
            .remove(&handle)
            .ok_or(ProviderError::NotFound)?;

        let result = tokio::time::timeout(
            self.config.timeout,
            self.run_products(&handle, &mut session, years),
        )
        .await;
        drop(session);

        match result {
            Ok(inner) => {
                if cfg!(debug_assertions)
                    && self.config.env != CodefEnv::Production
                    && let Err(ref e) = inner
                {
                    eprintln!("codef-err: {e}");
                }
                inner
            }
            Err(_) => Err(ProviderError::TimedOut),
        }
    }

    async fn run_products(
        &self,
        handle: &Handle,
        session: &mut PendingSession,
        years: TaxYears,
    ) -> Result<Scrape, ProviderError> {
        let two_way_opt = session.two_way.take();
        let prefetched_opt = session.prefetched_income.take();
        let identity = session.identity.expose();
        let method = session.method;
        let mut hometax_batch_id = session.batch_id.clone();
        let sandbox_enc =
            (self.config.env == CodefEnv::Sandbox).then_some(session.encrypted_identity.as_str());

        if self.config.one_shot_hometax {
            let run_wetax = Self::should_run_wetax(identity);
            let total_steps = if run_wetax { 3 } else { 2 };
            let skip_tax_cert =
                self.config.skip_tax_cert || self.is_hometax_tax_cert_night_window();
            let label = if skip_tax_cert {
                "1단계 · 홈택스 소득금액증명 (최근 3년)"
            } else {
                "1단계 · 홈택스 소득 3개년 · 납세증명"
            };
            self.set_progress(handle, 1, total_steps, label, two_way_opt.is_none());
            let mut nat_body = build_national_tax_body(identity, method, &hometax_batch_id);
            let debug_non_prod = cfg!(debug_assertions) && self.config.env != CodefEnv::Production;

            // Push 1 (홈택스 0001): once the user confirms Push 1, queue at most ONE `national_tax`
            // alongside `proof_income (is2Way=true)` so CODEF's newly authenticated 0001 session
            // serves `national_tax` without colliding with an earlier parked request (`CF-00016`).
            let (income_parsed, queued_nat_outcome) = if let Some(mut two_way) = two_way_opt {
                let mut attempt = 0usize;
                let mut reopen_count = 0usize;
                let mut nat_waiter: Option<QueuedOutcomeTask> = None;
                loop {
                    self.set_pending_cancel(
                        handle,
                        PROOF_INCOME_PATH,
                        build_proof_income_body(
                            identity,
                            method,
                            &hometax_batch_id,
                            years,
                            sandbox_enc,
                        ),
                        &two_way,
                    );
                    self.wait_two_way_slot(handle, 1, attempt).await;
                    let spawned_fresh = if skip_tax_cert {
                        false
                    } else if nat_waiter
                        .as_ref()
                        .is_none_or(QueuedOutcomeTask::is_finished)
                    {
                        let token = self.bearer_token().await?;
                        let nat_payload =
                            Zeroizing::new(serde_json::to_vec(&nat_body).map_err(|_| {
                                ProviderError::Malformed {
                                    field: "national_tax",
                                }
                            })?);
                        let http = self.http.clone();
                        let calls = Arc::clone(&self.calls);
                        let url = format!("{}{}", self.config.api_base, NATIONAL_TAX_CERT_PATH);
                        nat_waiter = Some(QueuedOutcomeTask::spawn(async move {
                            Self::post_product_raw(
                                &http,
                                &calls,
                                &url,
                                token,
                                nat_payload,
                                ("national_tax", false, debug_non_prod),
                            )
                            .await
                        }));
                        true
                    } else {
                        false
                    };
                    if spawned_fresh {
                        tokio::time::sleep(self.queued_settle_delay()).await;
                    }
                    let base = build_proof_income_body(
                        identity,
                        method,
                        &hometax_batch_id,
                        years,
                        sandbox_enc,
                    );
                    let mut cont = build_two_way_continue_body(base, &two_way, true);
                    let res = self
                        .post_product(PROOF_INCOME_PATH, &cont, "proof_income")
                        .await;
                    scrub_json_value(&mut cont);
                    drop(cont);
                    match res? {
                        CodefOutcome::Ok(data) => {
                            let parsed =
                                parse_proof_income(data, years, self.config.allow_masked_sandbox)?;
                            break (parsed, nat_waiter);
                        }
                        CodefOutcome::TwoWay(next) => {
                            two_way = next;
                            attempt += 1;
                        }
                        CodefOutcome::RetryableNotSigned => {
                            if reopen_count >= 2 {
                                return Err(ProviderError::TimedOut);
                            }
                            reopen_count += 1;
                            nat_waiter = None;
                            hometax_batch_id = format!("vc-{}", Self::random_hex_16());
                            nat_body = build_national_tax_body(identity, method, &hometax_batch_id);
                            let mut fresh_body = build_proof_income_body(
                                identity,
                                method,
                                &hometax_batch_id,
                                years,
                                sandbox_enc,
                            );
                            let fresh_res = self
                                .post_product(PROOF_INCOME_PATH, &fresh_body, "proof_income")
                                .await;
                            scrub_json_value(&mut fresh_body);
                            drop(fresh_body);
                            match fresh_res? {
                                CodefOutcome::Ok(data) => {
                                    let parsed = parse_proof_income(
                                        data,
                                        years,
                                        self.config.allow_masked_sandbox,
                                    )?;
                                    break (parsed, None);
                                }
                                CodefOutcome::TwoWay(next) => {
                                    two_way = next;
                                    attempt += 1;
                                }
                                CodefOutcome::RetryableNotSigned => {
                                    return Err(ProviderError::TimedOut);
                                }
                            }
                        }
                    }
                }
            } else if let Some(prefetched) = prefetched_opt {
                (prefetched, None)
            } else {
                return Err(ProviderError::NotFound);
            };

            let (national_tax_opt, advisory_major_arrears) = if skip_tax_cert {
                (None, None)
            } else if self.config.advisory_national_tax {
                // Zero-extra-push advisory mode: read the piggybacked `tax-cert-all` outcome only
                // if it resolved cleanly on Push 1. Never request a 2-way extra push or fail auth.
                let first_nat_res = match queued_nat_outcome {
                    Some(task) => task.join().await,
                    None => {
                        self.post_product(NATIONAL_TAX_CERT_PATH, &nat_body, "national_tax")
                            .await
                    }
                };
                match first_nat_res {
                    Ok(CodefOutcome::Ok(data)) => {
                        let major = parse_national_tax_major_arrears(data).ok();
                        (major, major)
                    }
                    _ => (None, None),
                }
            } else {
                let first_nat_res = match queued_nat_outcome {
                    Some(task) => task.join().await,
                    None => {
                        self.post_product(NATIONAL_TAX_CERT_PATH, &nat_body, "national_tax")
                            .await
                    }
                };
                let strict = match first_nat_res {
                    Ok(CodefOutcome::Ok(data)) => Some(parse_national_tax_arrears(data)?),
                    Ok(CodefOutcome::RetryableNotSigned) => None,
                    Ok(CodefOutcome::TwoWay(mut two_way)) => {
                        let mut attempt = 0usize;
                        let nat_data_opt = loop {
                            self.set_pending_cancel(
                                handle,
                                NATIONAL_TAX_CERT_PATH,
                                nat_body.clone(),
                                &two_way,
                            );
                            self.wait_two_way_slot(handle, 1, attempt).await;
                            let mut cont =
                                build_two_way_continue_body(nat_body.clone(), &two_way, true);
                            let res = self
                                .post_product(NATIONAL_TAX_CERT_PATH, &cont, "national_tax")
                                .await;
                            scrub_json_value(&mut cont);
                            drop(cont);
                            match res {
                                Ok(CodefOutcome::Ok(data)) => break Some(data),
                                Ok(CodefOutcome::TwoWay(next)) => {
                                    two_way = next;
                                    attempt += 1;
                                }
                                Ok(CodefOutcome::RetryableNotSigned)
                                | Err(ProviderError::Unavailable | ProviderError::ServiceHours) => {
                                    break None;
                                }
                                Err(err) => return Err(err),
                            }
                        };
                        match nat_data_opt {
                            Some(data) => Some(parse_national_tax_arrears(data)?),
                            None => None,
                        }
                    }
                    // When Hometax `납세증명서` is in maintenance / outside 06:00~22:00 KST
                    // (`CF-12041`), degrade `national_tax` gracefully to `None` instead of
                    // firing a second unauthenticated 2-way push or aborting 3-year income fetch.
                    Err(ProviderError::Unavailable | ProviderError::ServiceHours) => None,
                    Err(err) => return Err(err),
                };
                (strict, strict)
            };

            // Push 2 (연말정산간소화 0004 다건 요청): stagger all 3 귀속 years 600ms apart under
            // one `yeartax_batch_id` so all 3 years share a single KakaoTalk/Toss/PASS approval.
            self.set_progress(
                handle,
                2,
                total_steps,
                "2단계 · 연말정산 실측 지출 · 보험료 (최근 3년)",
                true,
            );
            let yeartax_batch_id = format!("vc-yt-{}", Self::random_hex_16());
            let ys = years.years();
            let body0 = build_income_tax_credit_body(identity, method, &yeartax_batch_id, ys[0]);
            let body1 = build_income_tax_credit_body(identity, method, &yeartax_batch_id, ys[1]);
            let body2 = build_income_tax_credit_body(identity, method, &yeartax_batch_id, ys[2]);
            let stagger = self.stagger_delay();

            let yt0_fut = async {
                let first = self
                    .post_product(INCOME_TAX_CREDIT_PATH, &body0, "income_tax_credit")
                    .await?;
                match first {
                    CodefOutcome::Ok(data) => {
                        parse_year_end_tax(data, self.config.allow_masked_sandbox)
                    }
                    CodefOutcome::RetryableNotSigned => Err(ProviderError::Unavailable),
                    CodefOutcome::TwoWay(mut two_way) => {
                        let mut attempt = 0usize;
                        let mut reopen_count = 0usize;
                        let mut active_body0 = body0.clone();
                        loop {
                            self.set_pending_cancel(
                                handle,
                                INCOME_TAX_CREDIT_PATH,
                                active_body0.clone(),
                                &two_way,
                            );
                            self.wait_two_way_slot(handle, 2, attempt).await;
                            let mut cont =
                                build_two_way_continue_body(active_body0.clone(), &two_way, true);
                            let step_res = self
                                .post_product(INCOME_TAX_CREDIT_PATH, &cont, "income_tax_credit")
                                .await;
                            scrub_json_value(&mut cont);
                            match step_res? {
                                CodefOutcome::Ok(data) => {
                                    scrub_json_value(&mut active_body0);
                                    return parse_year_end_tax(
                                        data,
                                        self.config.allow_masked_sandbox,
                                    );
                                }
                                CodefOutcome::TwoWay(next) => {
                                    two_way = next;
                                    attempt += 1;
                                }
                                CodefOutcome::RetryableNotSigned => {
                                    if reopen_count >= 2 {
                                        scrub_json_value(&mut active_body0);
                                        return Err(ProviderError::TimedOut);
                                    }
                                    reopen_count += 1;
                                    let retry_batch = format!("vc-yt-{}", Self::random_hex_16());
                                    scrub_json_value(&mut active_body0);
                                    active_body0 = build_income_tax_credit_body(
                                        identity,
                                        method,
                                        &retry_batch,
                                        ys[0],
                                    );
                                    match self
                                        .post_product(
                                            INCOME_TAX_CREDIT_PATH,
                                            &active_body0,
                                            "income_tax_credit",
                                        )
                                        .await?
                                    {
                                        CodefOutcome::Ok(data) => {
                                            scrub_json_value(&mut active_body0);
                                            return parse_year_end_tax(
                                                data,
                                                self.config.allow_masked_sandbox,
                                            );
                                        }
                                        CodefOutcome::TwoWay(next) => {
                                            two_way = next;
                                            attempt += 1;
                                        }
                                        CodefOutcome::RetryableNotSigned => {
                                            scrub_json_value(&mut active_body0);
                                            return Err(ProviderError::TimedOut);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            };
            let yt1_queued = async {
                tokio::time::sleep(stagger).await;
                self.post_product(INCOME_TAX_CREDIT_PATH, &body1, "income_tax_credit")
                    .await
            };
            let yt2_queued = async {
                tokio::time::sleep(stagger * 2).await;
                self.post_product(INCOME_TAX_CREDIT_PATH, &body2, "income_tax_credit")
                    .await
            };

            let (yt0_res, yt1_raw, yt2_raw) = tokio::join!(yt0_fut, yt1_queued, yt2_queued);
            let yt0 = yt0_res?;
            let yt1_outcome = match yt1_raw {
                Err(ProviderError::Unavailable) => {
                    tokio::time::sleep(self.queued_settle_delay()).await;
                    self.post_product(INCOME_TAX_CREDIT_PATH, &body1, "income_tax_credit")
                        .await?
                }
                other => other?,
            };
            let yt2_outcome = match yt2_raw {
                Err(ProviderError::Unavailable) => {
                    tokio::time::sleep(self.queued_settle_delay()).await;
                    self.post_product(INCOME_TAX_CREDIT_PATH, &body2, "income_tax_credit")
                        .await?
                }
                other => other?,
            };
            let yt1 = self
                .resolve_queued_yeartax(handle, &body1, yt1_outcome)
                .await?;
            let yt2 = self
                .resolve_queued_yeartax(handle, &body2, yt2_outcome)
                .await?;

            let mut yt_map: HashMap<u16, ParsedYearEndTax> = HashMap::new();
            yt_map.insert(ys[0], yt0);
            yt_map.insert(ys[1], yt1);
            yt_map.insert(ys[2], yt2);

            let mut inst_sav_3y: i64 = 0;
            let mut has_loan_ded = false;
            let mut latest_jeonse_est: i64 = 0;
            let mut latest_mortgage_est: i64 = 0;
            let mut max_deps: u8 = 0;
            let mut latest_yt_health: Option<i64> = None;
            for &y in &ys {
                if let Some(yt) = yt_map.get(&y) {
                    inst_sav_3y = inst_sav_3y.saturating_add(yt.institutional_savings);
                    if yt.housing_loan_repay > 0 {
                        has_loan_ded = true;
                    }
                    latest_jeonse_est = yt.jeonse_loan_principal_est;
                    latest_mortgage_est = yt.mortgage_loan_principal_est;
                    max_deps = max_deps.max(yt.dependent_count);
                    if yt.health_paid.is_some_and(|h| h > 0) {
                        latest_yt_health = yt.health_paid;
                    }
                }
            }
            let one_shot_nhis_est = latest_yt_health.map(|hp| {
                let health_only = (hp * 10_000) / 11_314;
                ((i128::from(health_only) * 100_000) / 3_595).clamp(0, 1_532_708_760) as i64
            });

            let mut income_map: HashMap<u16, super::scrape::IncomeStatement> = HashMap::new();
            for (y, stmt) in &income_parsed.years {
                income_map.insert(
                    *y,
                    super::scrape::IncomeStatement {
                        income: stmt.income,
                        decided_tax: stmt.decided_tax,
                    },
                );
            }

            // Fallback statutory employee NHIS+LTC (~4.00%) only when `"0"` (건강보험) is absent
            // from that year's 연말정산간소화 record (e.g. regional/dependent).
            const STATUTORY_HEALTH_EMPLOYEE_BP: i64 = 400;
            let scraped_years = years
                .years()
                .into_iter()
                .map(|year| {
                    let inc = income_map.remove(&year);
                    let yt = yt_map.remove(&year);
                    let est_health = inc
                        .as_ref()
                        .map(|s| s.income.max(0) * STATUTORY_HEALTH_EMPLOYEE_BP / 10_000);
                    let health_paid = yt.as_ref().and_then(|p| p.health_paid).or(est_health);
                    let card_and_cash =
                        Some(yt.as_ref().and_then(|p| p.card_and_cash).unwrap_or(0));
                    ScrapedYear {
                        year,
                        income: inc,
                        card_and_cash,
                        health_paid,
                    }
                })
                .collect();

            // Push 3 (위택스 재산세): optional homeowner property-tax lookup for official price bands.
            let housing: Option<ScrapedHousing> = if run_wetax {
                self.fetch_wetax_housing(handle, identity, method, 3, total_steps)
                    .await
            } else {
                None
            };

            // `isIdentityViewYn: "0"` masks digit 7 of `resUserIdentiyNo` (`930417-*******`),
            // and the published KOSIS percentile table compares all 1인 가구 independent of sex.
            let sex = Self::sex_from_rrn_back(identity)
                .or(income_parsed.sex)
                .unwrap_or(ScrapedSex::Male);

            return Ok(Scrape {
                birth_year: identity.birth_date.year,
                sex,
                years: scraped_years,
                arrears: ScrapedArrears {
                    national_tax: national_tax_opt,
                    local_tax: None,
                    health_premium: None,
                },
                housing,
                signals: ScrapeSignals {
                    nhis_current_annual_wage_est: one_shot_nhis_est,
                    institutional_savings_3y_won: inst_sav_3y,
                    financial_income_annual_max_won: income_parsed.financial_income_max,
                    has_housing_loan_deduction: has_loan_ded,
                    estimated_jeonse_debt_won: latest_jeonse_est,
                    estimated_mortgage_debt_won: latest_mortgage_est,
                    detected_dependents: max_deps,
                    national_tax_major_arrears: advisory_major_arrears,
                },
            });
        }

        let run_wetax = Self::should_run_wetax(identity);
        let total_steps = if run_wetax { 8 } else { 7 };
        let yeartax_batch_id = format!("vc-yt-{}", Self::random_hex_16());
        let nhis_batch_id = format!("vc-nh-{}", Self::random_hex_16());
        let gov24_batch_id = format!("vc-gv-{}", Self::random_hex_16());

        // 1. Complete 2-way 간편인증 if pending, or use prefetched 소득금액증명.
        self.set_progress(
            handle,
            1,
            total_steps,
            "홈택스 소득금액증명 (3개년)",
            two_way_opt.is_none(),
        );
        let income_parsed = if let Some(mut two_way) = two_way_opt {
            let mut attempt = 0usize;
            let mut reopen_count = 0usize;
            loop {
                self.wait_two_way_slot(handle, 1, attempt).await;
                let base = build_proof_income_body(
                    identity,
                    method,
                    &hometax_batch_id,
                    years,
                    sandbox_enc,
                );
                let mut cont = build_two_way_continue_body(base, &two_way, true);
                let step_res = self
                    .post_product(PROOF_INCOME_PATH, &cont, "proof_income")
                    .await;
                scrub_json_value(&mut cont);
                match step_res? {
                    CodefOutcome::Ok(data) => {
                        break parse_proof_income(data, years, self.config.allow_masked_sandbox)?;
                    }
                    CodefOutcome::TwoWay(next) => {
                        two_way = next;
                        attempt += 1;
                    }
                    CodefOutcome::RetryableNotSigned => {
                        if reopen_count >= 2 {
                            return Err(ProviderError::TimedOut);
                        }
                        reopen_count += 1;
                        hometax_batch_id = format!("vc-{}", Self::random_hex_16());
                        let mut fresh = build_proof_income_body(
                            identity,
                            method,
                            &hometax_batch_id,
                            years,
                            sandbox_enc,
                        );
                        let fresh_res = self
                            .post_product(PROOF_INCOME_PATH, &fresh, "proof_income")
                            .await;
                        scrub_json_value(&mut fresh);
                        match fresh_res? {
                            CodefOutcome::Ok(data) => {
                                break parse_proof_income(
                                    data,
                                    years,
                                    self.config.allow_masked_sandbox,
                                )?;
                            }
                            CodefOutcome::TwoWay(next) => {
                                two_way = next;
                                attempt += 1;
                            }
                            CodefOutcome::RetryableNotSigned => {
                                return Err(ProviderError::TimedOut);
                            }
                        }
                    }
                }
            }
        } else if let Some(prefetched) = prefetched_opt {
            let matches_years = prefetched.years.iter().all(|(y, _)| years.contains(*y));
            if matches_years {
                prefetched
            } else {
                let body = build_proof_income_body(
                    identity,
                    method,
                    &hometax_batch_id,
                    years,
                    sandbox_enc,
                );
                let data = self
                    .expect_ok(handle, PROOF_INCOME_PATH, &body, "proof_income")
                    .await?;
                parse_proof_income(data, years, self.config.allow_masked_sandbox)?
            }
        } else {
            return Err(ProviderError::NotFound);
        };

        // 2. 연말정산 신용카드·현금영수증 합계 for each requested year (separate 0004 batch id).
        let mut card_by_year: HashMap<u16, Option<i64>> = HashMap::new();
        let mut full_inst_sav_3y: i64 = 0;
        let mut full_has_loan_ded = false;
        let mut full_latest_jeonse_est: i64 = 0;
        let mut full_latest_mortgage_est: i64 = 0;
        let mut full_max_deps: u8 = 0;
        for (idx, year) in years.years().into_iter().enumerate() {
            let label = match idx {
                0 => "연말정산 카드·현금영수증 (1/3년)",
                1 => "연말정산 카드·현금영수증 (2/3년)",
                _ => "연말정산 카드·현금영수증 (3/3년)",
            };
            self.set_progress(handle, (idx as u8) + 2, total_steps, label, true);
            let body = build_income_tax_credit_body(identity, method, &yeartax_batch_id, year);
            let data = self
                .expect_ok(handle, INCOME_TAX_CREDIT_PATH, &body, "income_tax_credit")
                .await?;
            let yt = parse_year_end_tax(data, self.config.allow_masked_sandbox)?;
            full_inst_sav_3y = full_inst_sav_3y.saturating_add(yt.institutional_savings);
            if yt.housing_loan_repay > 0 {
                full_has_loan_ded = true;
            }
            full_latest_jeonse_est = yt.jeonse_loan_principal_est;
            full_latest_mortgage_est = yt.mortgage_loan_principal_est;
            full_max_deps = full_max_deps.max(yt.dependent_count);
            card_by_year.insert(year, yt.card_and_cash);
        }

        // 3. 국민건강보험공단 보험료 납부확인서 (covers annual health_paid + health arrears).
        self.set_progress(
            handle,
            5,
            total_steps,
            "건강보험료 납부확인서 (3개년)",
            true,
        );
        let nhis_body = build_nhis_payment_body(identity, method, &nhis_batch_id, years);
        let nhis_data = self
            .expect_ok(handle, NHIS_PAYMENT_PATH, &nhis_body, "nhis_payment")
            .await?;
        let nhis = parse_nhis_payment(nhis_data, years, self.config.allow_masked_sandbox)?;

        // 4. 국세 납세증명서 (홈택스, same 0001 batch id as proof_income).
        self.set_progress(handle, 6, total_steps, "국세 납세증명서", true);
        let nat_body = build_national_tax_body(identity, method, &hometax_batch_id);
        let nat_data = self
            .expect_ok(handle, NATIONAL_TAX_CERT_PATH, &nat_body, "national_tax")
            .await?;
        let national_tax = parse_national_tax_arrears(nat_data)?;

        // 5. 지방세 납세증명 (정부24).
        self.set_progress(handle, 7, total_steps, "지방세 납세증명서", true);
        let loc_body = build_local_tax_body(identity, method, &gov24_batch_id);
        let loc_data = self
            .expect_ok(handle, LOCAL_TAX_CERT_PATH, &loc_body, "local_tax")
            .await?;
        let local_tax = parse_local_tax_arrears(loc_data)?;

        // 6. Optional homeowner WeTax housing lookup (only when user opts in via toggle).
        let housing = if run_wetax {
            self.fetch_wetax_housing(handle, identity, method, 8, total_steps)
                .await
        } else {
            None
        };

        // Assemble Scrape strictly in requested years order.
        let mut income_map: HashMap<u16, super::scrape::IncomeStatement> = HashMap::new();
        for (y, stmt) in &income_parsed.years {
            income_map.insert(
                *y,
                super::scrape::IncomeStatement {
                    income: stmt.income,
                    decided_tax: stmt.decided_tax,
                },
            );
        }
        let health_map: HashMap<u16, i64> = nhis.paid_by_year.iter().copied().collect();

        let scraped_years = years
            .years()
            .into_iter()
            .map(|year| ScrapedYear {
                year,
                income: income_map.remove(&year),
                card_and_cash: card_by_year.get(&year).copied().flatten(),
                health_paid: health_map.get(&year).copied(),
            })
            .collect();

        let sex = income_parsed
            .sex
            .unwrap_or(if self.config.allow_masked_sandbox {
                ScrapedSex::Male
            } else {
                ScrapedSex::Missing
            });

        Ok(Scrape {
            birth_year: identity.birth_date.year,
            sex,
            years: scraped_years,
            arrears: ScrapedArrears {
                national_tax: Some(national_tax),
                local_tax: Some(local_tax),
                health_premium: Some(nhis.has_arrears),
            },
            housing,
            signals: ScrapeSignals {
                nhis_current_annual_wage_est: nhis.current_annual_wage_est,
                institutional_savings_3y_won: full_inst_sav_3y,
                financial_income_annual_max_won: income_parsed.financial_income_max,
                has_housing_loan_deduction: full_has_loan_ded,
                estimated_jeonse_debt_won: full_latest_jeonse_est,
                estimated_mortgage_debt_won: full_latest_mortgage_est,
                detected_dependents: full_max_deps,
                national_tax_major_arrears: Some(national_tax),
            },
        })
    }

    async fn fetch_wetax_housing(
        &self,
        handle: &Handle,
        identity: &Identity,
        method: AuthMethod,
        step: u8,
        total_steps: u8,
    ) -> Option<ScrapedHousing> {
        let label = if step == 3 {
            "3단계 · 위택스 재산세 · 보유 주택 공시가격"
        } else {
            "위택스 재산세 · 보유 주택 공시가격"
        };
        self.set_progress(handle, step, total_steps, label, true);
        let today = CivilDate::from_unix_korea(UnixSeconds::now().0);
        let wetax_batch_id = format!("vc-wt-{}", Self::random_hex_16());
        let wetax_body = build_wetax_payment_body(identity, method, &wetax_batch_id, today);
        let mut payloads: Vec<Value> = Vec::with_capacity(2);
        match self
            .expect_ok_at_step(
                handle,
                WETAX_PAYMENT_RESULT_PATH,
                &wetax_body,
                "wetax_payment_result",
                step,
            )
            .await
        {
            Ok(data) => payloads.push(data),
            Err(ProviderError::NotFound) => {}
            Err(err) => {
                if cfg!(debug_assertions) && self.config.env != CodefEnv::Production {
                    eprintln!("codef-debug: wetax_payment_result skipped: {err}");
                }
            }
        }
        if payloads.is_empty()
            && let Ok(data) = self
                .expect_ok_at_step(
                    handle,
                    WETAX_PAYMENT_CONFIRM_PATH,
                    &wetax_body,
                    "wetax_payment_confirm",
                    step,
                )
                .await
        {
            payloads.push(data);
        }
        let parsed = if payloads.is_empty() {
            None
        } else {
            let res = parse_wetax_housing(&payloads, self.config.allow_masked_sandbox);
            if cfg!(debug_assertions) && self.config.env != CodefEnv::Production {
                match &res {
                    Ok(h) => eprintln!(
                        "codef-debug: wetax parsed property_count={} has_base={}",
                        h.property_count,
                        h.tax_base_won > 0
                    ),
                    Err(err) => eprintln!("codef-debug: wetax parse error: {err}"),
                }
            }
            res.ok()
        };
        for p in &mut payloads {
            scrub_json_value(p);
        }
        drop(payloads);
        parsed
    }

    async fn resolve_queued_yeartax(
        &self,
        handle: &Handle,
        body: &Value,
        outcome: CodefOutcome,
    ) -> Result<ParsedYearEndTax, ProviderError> {
        let mut current = match outcome {
            CodefOutcome::RetryableNotSigned => {
                self.post_product(INCOME_TAX_CREDIT_PATH, body, "income_tax_credit")
                    .await?
            }
            other => other,
        };
        match current {
            CodefOutcome::Ok(data) => parse_year_end_tax(data, self.config.allow_masked_sandbox),
            CodefOutcome::RetryableNotSigned => Err(ProviderError::TimedOut),
            CodefOutcome::TwoWay(ref mut two_way_ref) => {
                let mut two_way = two_way_ref.clone();
                let mut attempt = 0usize;
                let mut reopen_count = 0usize;
                let mut active_body = body.clone();
                loop {
                    if attempt == 0 {
                        tokio::time::sleep(self.queued_settle_delay()).await;
                    } else {
                        self.wait_two_way_slot(handle, 2, attempt).await;
                    }
                    let mut cont = build_two_way_continue_body(active_body.clone(), &two_way, true);
                    let step_res = self
                        .post_product(INCOME_TAX_CREDIT_PATH, &cont, "income_tax_credit")
                        .await;
                    scrub_json_value(&mut cont);
                    match step_res? {
                        CodefOutcome::Ok(data) => {
                            scrub_json_value(&mut active_body);
                            return parse_year_end_tax(data, self.config.allow_masked_sandbox);
                        }
                        CodefOutcome::TwoWay(next) => {
                            two_way = next;
                            attempt += 1;
                        }
                        CodefOutcome::RetryableNotSigned => {
                            if reopen_count >= 2 {
                                scrub_json_value(&mut active_body);
                                return Err(ProviderError::TimedOut);
                            }
                            reopen_count += 1;
                            if let Some(obj) = active_body.as_object_mut() {
                                obj.insert(
                                    "id".into(),
                                    Value::String(format!("vc-yt-{}", Self::random_hex_16())),
                                );
                            }
                            match self
                                .post_product(
                                    INCOME_TAX_CREDIT_PATH,
                                    &active_body,
                                    "income_tax_credit",
                                )
                                .await?
                            {
                                CodefOutcome::Ok(data) => {
                                    scrub_json_value(&mut active_body);
                                    return parse_year_end_tax(
                                        data,
                                        self.config.allow_masked_sandbox,
                                    );
                                }
                                CodefOutcome::TwoWay(next) => {
                                    two_way = next;
                                    attempt += 1;
                                }
                                CodefOutcome::RetryableNotSigned => {
                                    scrub_json_value(&mut active_body);
                                    return Err(ProviderError::TimedOut);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    async fn expect_ok(
        &self,
        handle: &Handle,
        path: &str,
        body: &Value,
        field: &'static str,
    ) -> Result<Value, ProviderError> {
        self.expect_ok_at_step(handle, path, body, field, 2).await
    }

    async fn expect_ok_at_step(
        &self,
        handle: &Handle,
        path: &str,
        body: &Value,
        field: &'static str,
        step: u8,
    ) -> Result<Value, ProviderError> {
        match self.post_product(path, body, field).await? {
            CodefOutcome::Ok(data) => Ok(data),
            CodefOutcome::RetryableNotSigned => Err(ProviderError::Unavailable),
            CodefOutcome::TwoWay(mut two_way) => {
                let mut attempt = 0usize;
                let mut reopen_count = 0usize;
                let mut active_body = body.clone();
                loop {
                    self.wait_two_way_slot(handle, step, attempt).await;
                    let mut cont = build_two_way_continue_body(active_body.clone(), &two_way, true);
                    let step_res = self.post_product(path, &cont, field).await;
                    scrub_json_value(&mut cont);
                    match step_res? {
                        CodefOutcome::Ok(data) => {
                            scrub_json_value(&mut active_body);
                            return Ok(data);
                        }
                        CodefOutcome::TwoWay(next) => {
                            two_way = next;
                            attempt += 1;
                        }
                        CodefOutcome::RetryableNotSigned => {
                            if reopen_count >= 2 {
                                scrub_json_value(&mut active_body);
                                return Err(ProviderError::TimedOut);
                            }
                            reopen_count += 1;
                            if let Some(obj) = active_body.as_object_mut() {
                                obj.insert(
                                    "id".into(),
                                    Value::String(format!("vc-re-{}", Self::random_hex_16())),
                                );
                            }
                            match self.post_product(path, &active_body, field).await? {
                                CodefOutcome::Ok(data) => {
                                    scrub_json_value(&mut active_body);
                                    return Ok(data);
                                }
                                CodefOutcome::TwoWay(next) => {
                                    two_way = next;
                                    attempt += 1;
                                }
                                CodefOutcome::RetryableNotSigned => {
                                    scrub_json_value(&mut active_body);
                                    return Err(ProviderError::TimedOut);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Provider for CodefProvider {
    fn start<'a>(
        &'a self,
        identity: &'a Secret<Identity>,
        method: AuthMethod,
    ) -> BoxFuture<'a, Result<Pending, ProviderError>> {
        Box::pin(self.start_inner(identity, method))
    }

    fn fetch(
        &self,
        pending: Pending,
        years: TaxYears,
    ) -> BoxFuture<'_, Result<Scrape, ProviderError>> {
        Box::pin(self.fetch_inner(pending, years))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    fn test_spki_b64() -> String {
        let mut n = vec![0x00u8; 128];
        n[0] = 0xc5;
        n[127] = 0x0b;
        let mut int_n = vec![0x02, 0x81, 0x81, 0x00];
        int_n.extend_from_slice(&n);
        let int_e = [0x02, 0x03, 0x01, 0x00, 0x01];
        let mut rsa_seq = Vec::new();
        rsa_seq.extend_from_slice(&int_n);
        rsa_seq.extend_from_slice(&int_e);
        let mut rsa_tlv = vec![0x30, 0x81, rsa_seq.len() as u8];
        rsa_tlv.extend_from_slice(&rsa_seq);
        let mut bit_str = vec![0x03, 0x81, (rsa_tlv.len() + 1) as u8, 0x00];
        bit_str.extend_from_slice(&rsa_tlv);
        let alg_id: [u8; 15] = [
            0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05,
            0x00,
        ];
        let mut spki_body = Vec::new();
        spki_body.extend_from_slice(&alg_id);
        spki_body.extend_from_slice(&bit_str);
        let mut spki = vec![0x30, 0x81, spki_body.len() as u8];
        spki.extend_from_slice(&spki_body);
        BASE64.encode(&spki)
    }

    #[test]
    fn config_rejects_sandbox_and_http_in_production_and_redacts_debug() {
        let creds = CodefCredentials {
            client_id: "cid-secret-123".into(),
            client_secret: "csec-secret-456".into(),
            public_key: test_spki_b64(),
        };
        assert_eq!(format!("{creds:?}"), "CodefCredentials(..)");

        assert_eq!(
            CodefConfig::new(CodefEnv::Sandbox, creds.clone(), None, None, true).unwrap_err(),
            "non_prod_codef_env_in_production"
        );
        assert_eq!(
            CodefConfig::new(
                CodefEnv::Production,
                creds.clone(),
                Some("http://127.0.0.1:9999".into()),
                None,
                true,
            )
            .unwrap_err(),
            "insecure_codef_api_base_in_production"
        );

        let prod = CodefConfig::new(CodefEnv::Production, creds, None, None, true).unwrap();
        let printed = format!("{prod:?}");
        assert!(!printed.contains("cid-secret-123"));
        assert!(!printed.contains("csec-secret-456"));
    }
}
