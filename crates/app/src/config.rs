use std::collections::BTreeSet;

use enclave::AttestationPolicy;
use engine::CheckKind;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::http::funnel::TrustedProxies;
use crate::payments::toss::TossSettings;
use crate::rooms::state::parse_check_kind;

pub const DEFAULT_RESULT_RETENTION_DAYS: u32 = 7;
pub const DEFAULT_VERIFIED_PRICE_WON: i64 = 9_900;
pub const DEFAULT_APPROVALS_PER_PERSON: u8 = 2;
pub const DEFAULT_FAKE_WEBHOOK_SECRET: &str = "fake-webhook-secret";
pub const DEFAULT_SWEEP_INTERVAL_SECS: u64 = 5 * 60;
pub const DEFAULT_REFUND_BACKOFF_MS: u64 = 100;
pub const DEFAULT_ENCLAVE_DAILY_CAP: u64 = 1_000;
pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Development,
    Production,
}

/// Daily KST (UTC+9) operating window for Verified Simple-Auth checkout and authentication,
/// matching the common clean operating hours of Hometax (소득금액증명·납세증명서) and WeTax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceHours {
    pub start_hour_kst: u8,
    pub end_hour_kst: u8,
}

impl ServiceHours {
    pub const DEFAULT_CLEAN_KST: Self = Self {
        start_hour_kst: 8,
        end_hour_kst: 22,
    };

    pub fn is_open_at(self, now_utc: time::OffsetDateTime) -> bool {
        let kst_secs = now_utc.unix_timestamp().saturating_add(9 * 3_600);
        let hour = (kst_secs.rem_euclid(86_400) / 3_600) as u8;
        hour >= self.start_hour_kst && hour < self.end_hour_kst
    }

    pub fn is_open_now(self) -> bool {
        self.is_open_at(time::OffsetDateTime::now_utc())
    }

    pub fn label(self) -> String {
        format!("{:02}:00~{:02}:00", self.start_hour_kst, self.end_hour_kst)
    }

    pub fn open_time_label(self) -> String {
        format!("{:02}:00", self.start_hour_kst)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnclaveConfig {
    pub url: String,
    pub attestation: AttestationPolicy,
}

#[derive(Clone, PartialEq, Eq)]
pub enum PaymentSetup {
    Fake { webhook_secret: String },
    Toss(TossSettings),
}

impl std::fmt::Debug for PaymentSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PaymentSetup::Fake { .. } => f.write_str("PaymentSetup::Fake { .. }"),
            PaymentSetup::Toss(settings) => {
                f.debug_tuple("PaymentSetup::Toss").field(settings).finish()
            }
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct KakaoConfig {
    pub js_key: Option<String>,
    pub channel_public_id: Option<String>,
    pub bot_skill_secret: Option<Zeroizing<String>>,
    pub alimtalk_webhook_url: Option<String>,
    pub alimtalk_api_key: Option<Zeroizing<String>>,
    pub alimtalk_sender_key: Option<String>,
    pub alimtalk_template_code: Option<String>,
}

impl std::fmt::Debug for KakaoConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KakaoConfig")
            .field("js_key", &self.js_key)
            .field("channel_public_id", &self.channel_public_id)
            .field(
                "bot_skill_secret",
                &self.bot_skill_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("alimtalk_webhook_url", &self.alimtalk_webhook_url)
            .field(
                "alimtalk_api_key",
                &self.alimtalk_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("alimtalk_sender_key", &self.alimtalk_sender_key)
            .field("alimtalk_template_code", &self.alimtalk_template_code)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: String,
    pub env: AppEnv,
    pub enclave: Option<EnclaveConfig>,
    pub payment: PaymentSetup,
    pub verified_price_won: i64,
    pub verified_checks: BTreeSet<CheckKind>,
    pub approvals_per_person: u8,
    pub result_retention_days: u32,
    pub sweep_interval_secs: u64,
    pub refund_backoff_ms: u64,
    pub public_origin: Option<String>,
    pub enclave_origin: Option<String>,
    pub trusted_proxies: TrustedProxies,
    pub enclave_daily_cap: u64,
    pub db_max_connections: u32,
    pub service_hours: Option<ServiceHours>,
    pub kakao: KakaoConfig,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{0} is not set")]
    Missing(&'static str),
    #[error("{var} has an invalid value")]
    Invalid { var: &'static str },
    #[error("{var}={value} is refused when VERIFY_ENV=production")]
    ForbiddenInProduction {
        var: &'static str,
        value: &'static str,
    },
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn parse_env_and_attestation(
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(AppEnv, Option<AttestationPolicy>), ConfigError> {
        let env = match lookup("VERIFY_ENV")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .as_deref()
        {
            None | Some("development") => AppEnv::Development,
            Some("production") => AppEnv::Production,
            Some(_) => return Err(ConfigError::Invalid { var: "VERIFY_ENV" }),
        };

        let attestation = match lookup("ENCLAVE_ATTESTATION")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .as_deref()
        {
            None => None,
            Some("local") => {
                if env == AppEnv::Production {
                    return Err(ConfigError::ForbiddenInProduction {
                        var: "ENCLAVE_ATTESTATION",
                        value: "local",
                    });
                }
                Some(AttestationPolicy::Local)
            }
            Some("nitro") => Some(AttestationPolicy::Nitro(None)),
            Some(_) => {
                return Err(ConfigError::Invalid {
                    var: "ENCLAVE_ATTESTATION",
                });
            }
        };

        Ok((env, attestation))
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let (env, attestation) = Self::parse_env_and_attestation(&lookup)?;

        let database_url = lookup("DATABASE_URL")
            .filter(|v| !v.trim().is_empty())
            .ok_or(ConfigError::Missing("DATABASE_URL"))?;

        let enclave = lookup("ENCLAVE_URL")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(|url| EnclaveConfig {
                url,
                attestation: attestation.unwrap_or(AttestationPolicy::Nitro(None)),
            });

        let verified_checks = parse_verified_checks(lookup("VERIFIED_CHECKS").as_deref())?;
        let approvals_per_person =
            parse_approvals_per_person(lookup("APPROVALS_PER_PERSON").as_deref())?;
        let result_retention_days =
            parse_retention_days(lookup("RESULT_RETENTION_DAYS").as_deref())?;
        let verified_price_won = parse_price_won(lookup("VERIFIED_PRICE_WON").as_deref())?;
        let public_origin = parse_public_origin(env, lookup("PUBLIC_ORIGIN").as_deref())?;
        let trusted_proxies = parse_trusted_proxies(env, lookup("TRUSTED_PROXIES").as_deref())?;
        let enclave_origin = match (
            parse_origin(
                env,
                "ENCLAVE_ORIGIN",
                lookup("ENCLAVE_ORIGIN").as_deref(),
                false,
            )?,
            enclave.as_ref(),
            env,
        ) {
            (Some(origin), _, _) => Some(origin),
            (None, Some(_), AppEnv::Production) => {
                return Err(ConfigError::Missing("ENCLAVE_ORIGIN"));
            }
            (None, Some(cfg), AppEnv::Development) => {
                Some(cfg.url.trim().trim_end_matches('/').to_owned())
            }
            (None, None, _) => None,
        };
        let payment = parse_payment_setup(
            env,
            lookup("PAYMENT_GATEWAY").as_deref(),
            lookup("PAYMENT_WEBHOOK_SECRET").as_deref(),
            lookup("TOSS_SECRET_KEY").as_deref(),
            lookup("TOSS_CLIENT_KEY").as_deref(),
            lookup("TOSS_API_BASE").as_deref(),
        )?;
        let sweep_interval_secs = parse_positive_u64(
            lookup("SWEEP_INTERVAL_SECS").as_deref(),
            DEFAULT_SWEEP_INTERVAL_SECS,
            "SWEEP_INTERVAL_SECS",
        )?;
        let refund_backoff_ms = parse_u64(
            lookup("REFUND_BACKOFF_MS").as_deref(),
            DEFAULT_REFUND_BACKOFF_MS,
            "REFUND_BACKOFF_MS",
        )?;
        let enclave_daily_cap = parse_u64(
            lookup("ENCLAVE_DAILY_CAP").as_deref(),
            DEFAULT_ENCLAVE_DAILY_CAP,
            "ENCLAVE_DAILY_CAP",
        )?;
        let db_max_connections = parse_db_max_connections(lookup("DB_MAX_CONNECTIONS").as_deref())?;
        let service_hours = parse_service_hours(lookup("SERVICE_HOURS_KST").as_deref())?;
        let kakao = parse_kakao_config(env, &lookup)?;

        Ok(Self {
            database_url,
            env,
            enclave,
            payment,
            verified_price_won,
            verified_checks,
            approvals_per_person,
            result_retention_days,
            sweep_interval_secs,
            refund_backoff_ms,
            public_origin,
            enclave_origin,
            trusted_proxies,
            enclave_daily_cap,
            db_max_connections,
            service_hours,
            kakao,
        })
    }

    pub fn result_retention(&self) -> time::Duration {
        time::Duration::days(i64::from(self.result_retention_days))
    }

    pub fn sweep_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.sweep_interval_secs)
    }

    pub fn refund_backoff(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.refund_backoff_ms)
    }
}

pub fn parse_verified_checks(raw: Option<&str>) -> Result<BTreeSet<CheckKind>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(CheckKind::ALL.into_iter().collect());
    };
    if raw.eq_ignore_ascii_case("none") {
        return Ok(BTreeSet::new());
    }
    let mut checks = BTreeSet::new();
    for part in raw.split(',') {
        let item = part.trim();
        if item.is_empty() {
            return Err(ConfigError::Invalid {
                var: "VERIFIED_CHECKS",
            });
        }
        let kind = parse_check_kind(item).map_err(|_| ConfigError::Invalid {
            var: "VERIFIED_CHECKS",
        })?;
        checks.insert(kind);
    }
    Ok(checks)
}

fn parse_approvals_per_person(raw: Option<&str>) -> Result<u8, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_APPROVALS_PER_PERSON);
    };
    let count: u8 = raw.parse().map_err(|_| ConfigError::Invalid {
        var: "APPROVALS_PER_PERSON",
    })?;
    if count == 0 {
        return Err(ConfigError::Invalid {
            var: "APPROVALS_PER_PERSON",
        });
    }
    Ok(count)
}

fn parse_retention_days(raw: Option<&str>) -> Result<u32, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_RESULT_RETENTION_DAYS);
    };
    let days: u32 = raw.parse().map_err(|_| ConfigError::Invalid {
        var: "RESULT_RETENTION_DAYS",
    })?;
    if days == 0 {
        return Err(ConfigError::Invalid {
            var: "RESULT_RETENTION_DAYS",
        });
    }
    Ok(days)
}

fn parse_db_max_connections(raw: Option<&str>) -> Result<u32, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_DB_MAX_CONNECTIONS);
    };
    let max: u32 = raw.parse().map_err(|_| ConfigError::Invalid {
        var: "DB_MAX_CONNECTIONS",
    })?;
    if max == 0 || max > 100 {
        return Err(ConfigError::Invalid {
            var: "DB_MAX_CONNECTIONS",
        });
    }
    Ok(max)
}

fn parse_kst_hour(token: &str) -> Option<u8> {
    let trimmed = token.trim();
    let hour_str = trimmed.strip_suffix(":00").unwrap_or(trimmed);
    let hour: u8 = hour_str.parse().ok()?;
    (hour <= 24).then_some(hour)
}

pub fn parse_service_hours(raw: Option<&str>) -> Result<Option<ServiceHours>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.eq_ignore_ascii_case("off")
        || raw.eq_ignore_ascii_case("none")
        || raw.eq_ignore_ascii_case("24h")
    {
        return Ok(None);
    }
    let Some((start_raw, end_raw)) = raw.split_once('-').or_else(|| raw.split_once('~')) else {
        return Err(ConfigError::Invalid {
            var: "SERVICE_HOURS_KST",
        });
    };
    let (Some(start_hour_kst), Some(end_hour_kst)) =
        (parse_kst_hour(start_raw), parse_kst_hour(end_raw))
    else {
        return Err(ConfigError::Invalid {
            var: "SERVICE_HOURS_KST",
        });
    };
    if start_hour_kst >= end_hour_kst || end_hour_kst > 24 {
        return Err(ConfigError::Invalid {
            var: "SERVICE_HOURS_KST",
        });
    }
    Ok(Some(ServiceHours {
        start_hour_kst,
        end_hour_kst,
    }))
}

fn parse_price_won(raw: Option<&str>) -> Result<i64, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_VERIFIED_PRICE_WON);
    };
    let price: i64 = raw.parse().map_err(|_| ConfigError::Invalid {
        var: "VERIFIED_PRICE_WON",
    })?;
    if price <= 0 {
        return Err(ConfigError::Invalid {
            var: "VERIFIED_PRICE_WON",
        });
    }
    Ok(price)
}

fn parse_payment_setup(
    env: AppEnv,
    gateway: Option<&str>,
    webhook_secret: Option<&str>,
    toss_secret_key: Option<&str>,
    toss_client_key: Option<&str>,
    toss_api_base: Option<&str>,
) -> Result<PaymentSetup, ConfigError> {
    let mode = gateway.map(str::trim).filter(|s| !s.is_empty());
    match mode {
        None | Some("fake") => {
            if env == AppEnv::Production {
                return Err(ConfigError::ForbiddenInProduction {
                    var: "PAYMENT_GATEWAY",
                    value: "fake",
                });
            }
            let secret = webhook_secret
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_FAKE_WEBHOOK_SECRET)
                .to_owned();
            Ok(PaymentSetup::Fake {
                webhook_secret: secret,
            })
        }
        Some("toss") => {
            let secret = toss_secret_key
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ConfigError::Missing("TOSS_SECRET_KEY"))?;
            let client = toss_client_key
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(ConfigError::Missing("TOSS_CLIENT_KEY"))?;
            let api_base = toss_api_base.map(str::trim).filter(|s| !s.is_empty());
            let settings = TossSettings::parse(secret, client, api_base).map_err(|_| {
                ConfigError::Invalid {
                    var: "TOSS_API_BASE",
                }
            })?;
            if env == AppEnv::Production {
                if settings.secret_key.is_test_key() {
                    return Err(ConfigError::ForbiddenInProduction {
                        var: "TOSS_SECRET_KEY",
                        value: "test_*",
                    });
                }
                if settings.client_key.starts_with("test_") {
                    return Err(ConfigError::ForbiddenInProduction {
                        var: "TOSS_CLIENT_KEY",
                        value: "test_*",
                    });
                }
                if settings.api_base.scheme() != "https" {
                    return Err(ConfigError::ForbiddenInProduction {
                        var: "TOSS_API_BASE",
                        value: "http://",
                    });
                }
            }
            Ok(PaymentSetup::Toss(settings))
        }
        Some(_) => Err(ConfigError::Invalid {
            var: "PAYMENT_GATEWAY",
        }),
    }
}

fn parse_positive_u64(
    raw: Option<&str>,
    default: u64,
    var: &'static str,
) -> Result<u64, ConfigError> {
    let value = parse_u64(raw, default, var)?;
    if value == 0 {
        return Err(ConfigError::Invalid { var });
    }
    Ok(value)
}

fn parse_u64(raw: Option<&str>, default: u64, var: &'static str) -> Result<u64, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default);
    };
    raw.parse().map_err(|_| ConfigError::Invalid { var })
}

fn parse_origin(
    env: AppEnv,
    var: &'static str,
    raw: Option<&str>,
    required: bool,
) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        if required {
            return Err(ConfigError::Missing(var));
        }
        return Ok(None);
    };
    let trimmed = raw.trim_end_matches('/');
    if trimmed.bytes().any(|b| {
        b.is_ascii_control()
            || matches!(
                b,
                b' ' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'\\' | b'@'
            )
    }) {
        return Err(ConfigError::Invalid { var });
    }
    let authority = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        if env == AppEnv::Production {
            return Err(ConfigError::ForbiddenInProduction {
                var,
                value: "http://",
            });
        }
        rest
    } else {
        return Err(ConfigError::Invalid { var });
    };
    if authority.is_empty() || authority.contains('/') {
        return Err(ConfigError::Invalid { var });
    }
    Ok(Some(trimmed.to_owned()))
}

fn parse_public_origin(env: AppEnv, raw: Option<&str>) -> Result<Option<String>, ConfigError> {
    parse_origin(env, "PUBLIC_ORIGIN", raw, env == AppEnv::Production)
}

pub fn parse_trusted_proxies(
    env: AppEnv,
    raw: Option<&str>,
) -> Result<TrustedProxies, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        if env == AppEnv::Production {
            return Err(ConfigError::Missing("TRUSTED_PROXIES"));
        }
        return Ok(TrustedProxies::empty());
    };
    TrustedProxies::parse(raw).map_err(|_| ConfigError::Invalid {
        var: "TRUSTED_PROXIES",
    })
}

fn parse_safe_token(var: &'static str, raw: Option<&str>) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.bytes().any(|b| {
        b.is_ascii_control() || matches!(b, b' ' | b'"' | b'\'' | b'<' | b'>' | b'\\' | b'`')
    }) {
        return Err(ConfigError::Invalid { var });
    }
    Ok(Some(raw.to_owned()))
}

fn parse_webhook_url(
    env: AppEnv,
    var: &'static str,
    raw: Option<&str>,
) -> Result<Option<String>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw
        .bytes()
        .any(|b| b.is_ascii_control() || matches!(b, b' ' | b'"' | b'\'' | b'<' | b'>'))
    {
        return Err(ConfigError::Invalid { var });
    }
    if let Some(rest) = raw.strip_prefix("https://") {
        if rest.is_empty() {
            return Err(ConfigError::Invalid { var });
        }
        Ok(Some(raw.to_owned()))
    } else if let Some(rest) = raw.strip_prefix("http://") {
        if env == AppEnv::Production {
            return Err(ConfigError::ForbiddenInProduction {
                var,
                value: "http://",
            });
        }
        if rest.is_empty() {
            return Err(ConfigError::Invalid { var });
        }
        Ok(Some(raw.to_owned()))
    } else {
        Err(ConfigError::Invalid { var })
    }
}

fn parse_kakao_config(
    env: AppEnv,
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<KakaoConfig, ConfigError> {
    let js_key = parse_safe_token("KAKAO_JS_KEY", lookup("KAKAO_JS_KEY").as_deref())?;
    let channel_public_id = parse_safe_token(
        "KAKAO_CHANNEL_PUBLIC_ID",
        lookup("KAKAO_CHANNEL_PUBLIC_ID").as_deref(),
    )?;
    let bot_skill_secret = lookup("KAKAO_BOT_SKILL_SECRET")
        .map(|v| Zeroizing::new(v.trim().to_owned()))
        .filter(|v| !v.is_empty());
    let alimtalk_webhook_url = parse_webhook_url(
        env,
        "KAKAO_ALIMTALK_WEBHOOK_URL",
        lookup("KAKAO_ALIMTALK_WEBHOOK_URL").as_deref(),
    )?;
    let alimtalk_api_key = lookup("KAKAO_ALIMTALK_API_KEY")
        .map(|v| Zeroizing::new(v.trim().to_owned()))
        .filter(|v| !v.is_empty());
    let alimtalk_sender_key = parse_safe_token(
        "KAKAO_ALIMTALK_SENDER_KEY",
        lookup("KAKAO_ALIMTALK_SENDER_KEY").as_deref(),
    )?;
    let alimtalk_template_code = parse_safe_token(
        "KAKAO_ALIMTALK_TEMPLATE_CODE",
        lookup("KAKAO_ALIMTALK_TEMPLATE_CODE").as_deref(),
    )?;
    Ok(KakaoConfig {
        js_key,
        channel_public_id,
        bot_skill_secret,
        alimtalk_webhook_url,
        alimtalk_api_key,
        alimtalk_sender_key,
        alimtalk_template_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map_lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn missing_database_url_names_the_variable() {
        let err = Config::from_lookup(|_| None).unwrap_err();
        assert_eq!(err.to_string(), "DATABASE_URL is not set");
    }

    #[test]
    fn service_hours_parses_kst_window_and_checks_boundaries() {
        let parsed = parse_service_hours(Some("08:00-22:00")).unwrap().unwrap();
        assert_eq!(parsed, ServiceHours::DEFAULT_CLEAN_KST);
        assert_eq!(parsed.label(), "08:00~22:00");
        assert_eq!(parsed.open_time_label(), "08:00");
        assert_eq!(parse_service_hours(Some("off")).unwrap(), None);
        assert_eq!(parse_service_hours(Some("24h")).unwrap(), None);
        assert!(parse_service_hours(Some("22:00-08:00")).is_err());

        // 07:59 KST = 22:59 UTC (previous day) -> closed
        let kst_0759 = time::OffsetDateTime::from_unix_timestamp(1_767_049_140).unwrap();
        // 08:00 KST = 23:00 UTC -> open
        let kst_0800 = kst_0759 + time::Duration::seconds(60);
        // 21:59 KST -> open
        let kst_2159 = kst_0800 + time::Duration::hours(13) + time::Duration::minutes(59);
        // 22:00 KST -> closed
        let kst_2200 = kst_0800 + time::Duration::hours(14);
        assert!(!parsed.is_open_at(kst_0759));
        assert!(parsed.is_open_at(kst_0800));
        assert!(parsed.is_open_at(kst_2159));
        assert!(!parsed.is_open_at(kst_2200));
    }

    #[test]
    fn blank_database_url_counts_as_missing() {
        let err = Config::from_lookup(map_lookup(&[("DATABASE_URL", "  ")])).unwrap_err();
        assert_eq!(err, ConfigError::Missing("DATABASE_URL"));
    }

    #[test]
    fn reads_database_url_and_defaults() {
        let config = Config::from_lookup(map_lookup(&[(
            "DATABASE_URL",
            "postgres://localhost/verify",
        )]))
        .unwrap();
        assert_eq!(config.database_url, "postgres://localhost/verify");
        assert_eq!(config.env, AppEnv::Development);
        assert_eq!(config.enclave, None);
        assert_eq!(
            config.verified_checks,
            CheckKind::ALL.into_iter().collect::<BTreeSet<_>>()
        );
        assert_eq!(config.result_retention_days, 7);
        assert_eq!(config.approvals_per_person, DEFAULT_APPROVALS_PER_PERSON);
        assert_eq!(config.db_max_connections, DEFAULT_DB_MAX_CONNECTIONS);
        let custom_pool = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://x"),
            ("DB_MAX_CONNECTIONS", "16"),
        ]))
        .expect("valid DB_MAX_CONNECTIONS");
        assert_eq!(custom_pool.db_max_connections, 16);
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://x"),
                ("DB_MAX_CONNECTIONS", "0"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "DB_MAX_CONNECTIONS"
            }
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://x"),
                ("DB_MAX_CONNECTIONS", "101"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "DB_MAX_CONNECTIONS"
            }
        );
        assert_eq!(config.enclave_origin, None);
        assert_eq!(config.verified_price_won, DEFAULT_VERIFIED_PRICE_WON);
        assert_eq!(
            config.payment,
            PaymentSetup::Fake {
                webhook_secret: DEFAULT_FAKE_WEBHOOK_SECRET.into(),
            }
        );
    }

    #[test]
    fn fake_gateway_is_refused_in_production_and_price_is_validated() {
        let missing_origin = Config::from_lookup(map_lookup(&[
            ("VERIFY_ENV", "production"),
            ("PAYMENT_GATEWAY", "fake"),
            ("DATABASE_URL", "postgres://localhost/verify"),
        ]))
        .unwrap_err();
        assert_eq!(missing_origin, ConfigError::Missing("PUBLIC_ORIGIN"));

        let missing_proxies = Config::from_lookup(map_lookup(&[
            ("VERIFY_ENV", "production"),
            ("PUBLIC_ORIGIN", "https://verify.co"),
            ("PAYMENT_GATEWAY", "fake"),
            ("DATABASE_URL", "postgres://localhost/verify"),
        ]))
        .unwrap_err();
        assert_eq!(missing_proxies, ConfigError::Missing("TRUSTED_PROXIES"));

        let err = Config::from_lookup(map_lookup(&[
            ("VERIFY_ENV", "production"),
            ("PUBLIC_ORIGIN", "https://verify.co"),
            ("TRUSTED_PROXIES", "127.0.0.1/32"),
            ("PAYMENT_GATEWAY", "fake"),
            ("DATABASE_URL", "postgres://localhost/verify"),
        ]))
        .unwrap_err();
        assert_eq!(
            err,
            ConfigError::ForbiddenInProduction {
                var: "PAYMENT_GATEWAY",
                value: "fake",
            }
        );

        let err = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("VERIFIED_PRICE_WON", "0"),
        ]))
        .unwrap_err();
        assert_eq!(
            err,
            ConfigError::Invalid {
                var: "VERIFIED_PRICE_WON"
            }
        );

        let cfg = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("VERIFIED_PRICE_WON", "19900"),
            ("PAYMENT_WEBHOOK_SECRET", "top-secret"),
        ]))
        .unwrap();
        assert_eq!(cfg.verified_price_won, 19_900);
        assert_eq!(
            cfg.payment,
            PaymentSetup::Fake {
                webhook_secret: "top-secret".into(),
            }
        );
        assert!(!format!("{:?}", cfg.payment).contains("top-secret"));
    }

    #[test]
    fn local_attestation_is_refused_in_production() {
        let err = Config::from_lookup(map_lookup(&[
            ("VERIFY_ENV", "production"),
            ("ENCLAVE_ATTESTATION", "local"),
            ("DATABASE_URL", "postgres://localhost/verify"),
        ]))
        .unwrap_err();
        assert_eq!(
            err,
            ConfigError::ForbiddenInProduction {
                var: "ENCLAVE_ATTESTATION",
                value: "local",
            }
        );
        assert!(err.to_string().contains("ENCLAVE_ATTESTATION"));
    }

    #[test]
    fn enclave_url_uses_local_attestation_in_development() {
        let config = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("ENCLAVE_URL", "http://127.0.0.1:4000"),
            ("ENCLAVE_ATTESTATION", "local"),
        ]))
        .unwrap();
        assert_eq!(
            config.enclave,
            Some(EnclaveConfig {
                url: "http://127.0.0.1:4000".into(),
                attestation: AttestationPolicy::Local,
            })
        );
    }

    #[test]
    fn verified_checks_and_retention_days_parse_and_validate() {
        let config = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("VERIFIED_CHECKS", "national_tax, health_insurance"),
            ("RESULT_RETENTION_DAYS", "14"),
        ]))
        .unwrap();
        assert_eq!(
            config.verified_checks,
            BTreeSet::from([CheckKind::NationalTax, CheckKind::HealthInsurance])
        );
        assert_eq!(config.result_retention_days, 14);

        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("VERIFIED_CHECKS", "national_tax,credit_score"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "VERIFIED_CHECKS"
            }
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("RESULT_RETENTION_DAYS", "0"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "RESULT_RETENTION_DAYS"
            }
        );
    }

    #[test]
    fn approvals_and_enclave_origin_parse_and_fallback() {
        let fallback = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("ENCLAVE_URL", "http://127.0.0.1:4000/"),
            ("ENCLAVE_ATTESTATION", "local"),
        ]))
        .unwrap();
        assert_eq!(fallback.approvals_per_person, 2);
        assert_eq!(
            fallback.enclave_origin.as_deref(),
            Some("http://127.0.0.1:4000")
        );

        let custom = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("ENCLAVE_URL", "http://127.0.0.1:4000"),
            ("ENCLAVE_ORIGIN", "https://auth.verify.co/"),
            ("APPROVALS_PER_PERSON", "1"),
            ("ENCLAVE_ATTESTATION", "local"),
        ]))
        .unwrap();
        assert_eq!(custom.approvals_per_person, 1);
        assert_eq!(
            custom.enclave_origin.as_deref(),
            Some("https://auth.verify.co")
        );

        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("APPROVALS_PER_PERSON", "0"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "APPROVALS_PER_PERSON"
            }
        );
    }

    #[test]
    fn public_origin_requires_explicit_origin_in_production_and_validates_syntax() {
        assert_eq!(
            parse_public_origin(AppEnv::Production, None),
            Err(ConfigError::Missing("PUBLIC_ORIGIN"))
        );
        assert_eq!(
            parse_public_origin(AppEnv::Production, Some("https://verify.co/")),
            Ok(Some("https://verify.co".to_owned()))
        );
        assert_eq!(parse_public_origin(AppEnv::Development, None), Ok(None));
        assert_eq!(
            parse_public_origin(AppEnv::Development, Some("https://verify.co/path")),
            Err(ConfigError::Invalid {
                var: "PUBLIC_ORIGIN"
            })
        );
        assert_eq!(
            parse_public_origin(AppEnv::Development, Some("javascript://verify.co")),
            Err(ConfigError::Invalid {
                var: "PUBLIC_ORIGIN"
            })
        );
        assert_eq!(
            parse_public_origin(AppEnv::Production, Some("http://verify.co")),
            Err(ConfigError::ForbiddenInProduction {
                var: "PUBLIC_ORIGIN",
                value: "http://",
            })
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("VERIFY_ENV", "production"),
                ("PUBLIC_ORIGIN", "https://verify.co"),
                ("TRUSTED_PROXIES", "127.0.0.1/32"),
                ("ENCLAVE_URL", "http://127.0.0.1:4000"),
                ("ENCLAVE_ATTESTATION", "nitro"),
                ("DATABASE_URL", "postgres://localhost/verify"),
            ]))
            .unwrap_err(),
            ConfigError::Missing("ENCLAVE_ORIGIN")
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("VERIFY_ENV", "production"),
                ("PUBLIC_ORIGIN", "https://verify.co"),
                ("TRUSTED_PROXIES", "127.0.0.1/32"),
                ("ENCLAVE_URL", "http://127.0.0.1:4000"),
                ("ENCLAVE_ORIGIN", "http://auth.verify.co"),
                ("ENCLAVE_ATTESTATION", "nitro"),
                ("DATABASE_URL", "postgres://localhost/verify"),
            ]))
            .unwrap_err(),
            ConfigError::ForbiddenInProduction {
                var: "ENCLAVE_ORIGIN",
                value: "http://",
            }
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("ENCLAVE_ORIGIN", "https://auth.verify.co/path"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "ENCLAVE_ORIGIN"
            }
        );
    }

    #[test]
    fn trusted_proxies_requires_non_empty_in_production_and_parses_cidrs() {
        assert_eq!(
            parse_trusted_proxies(AppEnv::Production, None),
            Err(ConfigError::Missing("TRUSTED_PROXIES"))
        );
        assert_eq!(
            parse_trusted_proxies(AppEnv::Production, Some("   ")),
            Err(ConfigError::Missing("TRUSTED_PROXIES"))
        );
        assert!(
            parse_trusted_proxies(AppEnv::Development, None)
                .unwrap()
                .is_empty()
        );
        let parsed = parse_trusted_proxies(
            AppEnv::Production,
            Some("127.0.0.1/32, 10.0.0.0/8, ::1/128"),
        )
        .unwrap();
        assert!(parsed.contains("127.0.0.1".parse().unwrap()));
        assert!(parsed.contains("10.9.8.7".parse().unwrap()));
        assert!(parsed.contains("::1".parse().unwrap()));
        assert!(!parsed.contains("203.0.113.1".parse().unwrap()));

        assert_eq!(
            parse_trusted_proxies(AppEnv::Development, Some("127.0.0.1")),
            Err(ConfigError::Invalid {
                var: "TRUSTED_PROXIES"
            })
        );
    }

    #[test]
    fn enclave_daily_cap_parses_default_zero_and_invalid() {
        let default_cfg = Config::from_lookup(map_lookup(&[(
            "DATABASE_URL",
            "postgres://localhost/verify",
        )]))
        .unwrap();
        assert_eq!(default_cfg.enclave_daily_cap, DEFAULT_ENCLAVE_DAILY_CAP);
        assert!(default_cfg.trusted_proxies.is_empty());

        let zero_cfg = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("ENCLAVE_DAILY_CAP", "0"),
        ]))
        .unwrap();
        assert_eq!(zero_cfg.enclave_daily_cap, 0);

        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("ENCLAVE_DAILY_CAP", "-1"),
            ]))
            .unwrap_err(),
            ConfigError::Invalid {
                var: "ENCLAVE_DAILY_CAP"
            }
        );
    }

    #[test]
    fn toss_payment_gateway_validates_keys_and_production_rules() {
        let dev_cfg = Config::from_lookup(map_lookup(&[
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("PAYMENT_GATEWAY", "toss"),
            ("TOSS_SECRET_KEY", "test_gsk_secret_123"),
            ("TOSS_CLIENT_KEY", "test_gck_client_123"),
        ]))
        .unwrap();
        assert!(!format!("{dev_cfg:?}").contains("test_gsk_secret_123"));
        assert!(matches!(dev_cfg.payment, PaymentSetup::Toss(_)));

        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("PAYMENT_GATEWAY", "toss"),
                ("TOSS_CLIENT_KEY", "test_gck_client_123"),
            ]))
            .unwrap_err(),
            ConfigError::Missing("TOSS_SECRET_KEY")
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("PAYMENT_GATEWAY", "toss"),
                ("TOSS_SECRET_KEY", "test_gsk_secret_123"),
            ]))
            .unwrap_err(),
            ConfigError::Missing("TOSS_CLIENT_KEY")
        );

        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("VERIFY_ENV", "production"),
                ("PUBLIC_ORIGIN", "https://verify.co"),
                ("TRUSTED_PROXIES", "127.0.0.1/32"),
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("PAYMENT_GATEWAY", "toss"),
                ("TOSS_SECRET_KEY", "test_gsk_secret_123"),
                ("TOSS_CLIENT_KEY", "live_gck_client_123"),
            ]))
            .unwrap_err(),
            ConfigError::ForbiddenInProduction {
                var: "TOSS_SECRET_KEY",
                value: "test_*",
            }
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("VERIFY_ENV", "production"),
                ("PUBLIC_ORIGIN", "https://verify.co"),
                ("TRUSTED_PROXIES", "127.0.0.1/32"),
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("PAYMENT_GATEWAY", "toss"),
                ("TOSS_SECRET_KEY", "live_gsk_secret_123"),
                ("TOSS_CLIENT_KEY", "test_gck_client_123"),
            ]))
            .unwrap_err(),
            ConfigError::ForbiddenInProduction {
                var: "TOSS_CLIENT_KEY",
                value: "test_*",
            }
        );
        assert_eq!(
            Config::from_lookup(map_lookup(&[
                ("VERIFY_ENV", "production"),
                ("PUBLIC_ORIGIN", "https://verify.co"),
                ("TRUSTED_PROXIES", "127.0.0.1/32"),
                ("DATABASE_URL", "postgres://localhost/verify"),
                ("PAYMENT_GATEWAY", "toss"),
                ("TOSS_SECRET_KEY", "live_gsk_secret_123"),
                ("TOSS_CLIENT_KEY", "live_gck_client_123"),
                ("TOSS_API_BASE", "http://127.0.0.1:9999"),
            ]))
            .unwrap_err(),
            ConfigError::ForbiddenInProduction {
                var: "TOSS_API_BASE",
                value: "http://",
            }
        );

        let prod_cfg = Config::from_lookup(map_lookup(&[
            ("VERIFY_ENV", "production"),
            ("PUBLIC_ORIGIN", "https://verify.co"),
            ("TRUSTED_PROXIES", "127.0.0.1/32"),
            ("DATABASE_URL", "postgres://localhost/verify"),
            ("PAYMENT_GATEWAY", "toss"),
            ("TOSS_SECRET_KEY", "live_gsk_secret_123"),
            ("TOSS_CLIENT_KEY", "live_gck_client_123"),
        ]))
        .unwrap();
        assert!(matches!(prod_cfg.payment, PaymentSetup::Toss(_)));
    }
}
