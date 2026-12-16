//! CODEF public-sector `Provider` implementation running inside the enclave over `reqwest` + `rustls`.
//!
//! Credentials, OAuth tokens, pending identities, and raw HTTP response buffers are zeroed on drop
//! and never logged or written to disk (decision 3).

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::codef_products::{
    CodefOutcome, INCOME_TAX_CREDIT_PATH, LOCAL_TAX_CERT_PATH, NATIONAL_TAX_CERT_PATH,
    NHIS_PAYMENT_PATH, PROOF_INCOME_PATH, ParsedProofIncome, RsaPublicKey, TwoWayInfo,
    build_income_tax_credit_body, build_local_tax_body, build_national_tax_body,
    build_nhis_payment_body, build_proof_income_body, build_two_way_continue_body, parse_envelope,
    parse_income_tax_credit, parse_local_tax_arrears, parse_national_tax_arrears,
    parse_nhis_payment, parse_proof_income,
};
use super::scrape::{ScrapedArrears, ScrapedSex, ScrapedYear};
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

pub const DEFAULT_CODEF_TIMEOUT: Duration = Duration::from_secs(120);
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

pub struct CodefProvider {
    config: CodefConfig,
    http: Client,
    token: AsyncMutex<Option<CachedToken>>,
    pending: Mutex<HashMap<Handle, PendingSession>>,
    calls: AtomicU64,
}

impl CodefProvider {
    pub fn new(config: CodefConfig) -> Result<Self, &'static str> {
        let http = Client::builder()
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .timeout(HTTP_REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "http_client_init_failed")?;
        Ok(Self {
            config,
            http,
            token: AsyncMutex::new(None),
            pending: Mutex::new(HashMap::new()),
            calls: AtomicU64::new(0),
        })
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
            carrier: inner.carrier,
        })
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
        self.calls.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .http
            .post(&url)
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
        parse_envelope(raw, field)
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
        let body = build_proof_income_body(
            inner,
            method,
            &batch_id,
            default_years,
            Some(&encrypted_identity),
        );

        let outcome = self
            .post_product(PROOF_INCOME_PATH, &body, "proof_income")
            .await?;

        let (two_way, prefetched_income) = match outcome {
            CodefOutcome::TwoWay(info) => (Some(info), None),
            CodefOutcome::Ok(data) => {
                let parsed =
                    parse_proof_income(data, default_years, self.config.allow_masked_sandbox)?;
                (None, Some(parsed))
            }
        };

        let handle = Handle::new(format!("codef-{}", Self::random_hex_16()));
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
        Ok(Pending::new(handle))
    }

    async fn fetch_inner(
        &self,
        pending: Pending,
        years: TaxYears,
    ) -> Result<Scrape, ProviderError> {
        let mut session = self
            .pending_guard()
            .remove(pending.handle())
            .ok_or(ProviderError::NotFound)?;

        let result =
            tokio::time::timeout(self.config.timeout, self.run_products(&mut session, years)).await;
        drop(session);

        match result {
            Ok(inner) => inner,
            Err(_) => Err(ProviderError::TimedOut),
        }
    }

    async fn run_products(
        &self,
        session: &mut PendingSession,
        years: TaxYears,
    ) -> Result<Scrape, ProviderError> {
        let identity = session.identity.expose();
        let method = session.method;
        let batch_id = session.batch_id.clone();

        // 1. Complete 2-way 간편인증 if pending, or use prefetched 소득금액증명.
        let income_parsed = if let Some(mut two_way) = session.two_way.take() {
            loop {
                let base = build_proof_income_body(
                    identity,
                    method,
                    &batch_id,
                    years,
                    Some(&session.encrypted_identity),
                );
                let cont = build_two_way_continue_body(base, &two_way, true);
                match self
                    .post_product(PROOF_INCOME_PATH, &cont, "proof_income")
                    .await?
                {
                    CodefOutcome::Ok(data) => {
                        break parse_proof_income(data, years, self.config.allow_masked_sandbox)?;
                    }
                    CodefOutcome::TwoWay(next) => {
                        two_way = next;
                        tokio::time::sleep(self.config.poll_interval).await;
                    }
                }
            }
        } else if let Some(prefetched) = session.prefetched_income.take() {
            let matches_years = prefetched.years.iter().all(|(y, _)| years.contains(*y));
            if matches_years {
                prefetched
            } else {
                let body = build_proof_income_body(
                    identity,
                    method,
                    &batch_id,
                    years,
                    Some(&session.encrypted_identity),
                );
                let data = self
                    .expect_ok(PROOF_INCOME_PATH, &body, "proof_income")
                    .await?;
                parse_proof_income(data, years, self.config.allow_masked_sandbox)?
            }
        } else {
            return Err(ProviderError::NotFound);
        };

        // 2. 연말정산 신용카드·현금영수증 합계 for each requested year (same 홈택스 batch id).
        let mut card_by_year: HashMap<u16, Option<i64>> = HashMap::new();
        for year in years.years() {
            let body = build_income_tax_credit_body(identity, method, &batch_id, year);
            let data = self
                .expect_ok(INCOME_TAX_CREDIT_PATH, &body, "income_tax_credit")
                .await?;
            let total = parse_income_tax_credit(data, self.config.allow_masked_sandbox)?;
            card_by_year.insert(year, total);
        }

        // 3. 국민건강보험공단 보험료 납부확인서 (covers annual health_paid + health arrears).
        let nhis_body = build_nhis_payment_body(identity, method, &batch_id, years);
        let nhis_data = self
            .expect_ok(NHIS_PAYMENT_PATH, &nhis_body, "nhis_payment")
            .await?;
        let nhis = parse_nhis_payment(nhis_data, years, self.config.allow_masked_sandbox)?;

        // 4. 국세 납세증명서 (홈택스, same batch id).
        let nat_body = build_national_tax_body(identity, method, &batch_id);
        let nat_data = self
            .expect_ok(NATIONAL_TAX_CERT_PATH, &nat_body, "national_tax")
            .await?;
        let national_tax = parse_national_tax_arrears(nat_data)?;

        // 5. 지방세 납세증명 (정부24).
        let loc_body = build_local_tax_body(identity, method, &batch_id);
        let loc_data = self
            .expect_ok(LOCAL_TAX_CERT_PATH, &loc_body, "local_tax")
            .await?;
        let local_tax = parse_local_tax_arrears(loc_data)?;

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
        })
    }

    async fn expect_ok(
        &self,
        path: &str,
        body: &Value,
        field: &'static str,
    ) -> Result<Value, ProviderError> {
        match self.post_product(path, body, field).await? {
            CodefOutcome::Ok(data) => Ok(data),
            CodefOutcome::TwoWay(mut two_way) => loop {
                let cont = build_two_way_continue_body(body.clone(), &two_way, true);
                match self.post_product(path, &cont, field).await? {
                    CodefOutcome::Ok(data) => return Ok(data),
                    CodefOutcome::TwoWay(next) => {
                        two_way = next;
                        tokio::time::sleep(self.config.poll_interval).await;
                    }
                }
            },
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
