use std::collections::BTreeSet;

use enclave::AttestationPolicy;
use engine::CheckKind;
use thiserror::Error;

use crate::rooms::state::parse_check_kind;

pub const DEFAULT_RESULT_RETENTION_DAYS: u32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    Development,
    Production,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnclaveConfig {
    pub url: String,
    pub attestation: AttestationPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub database_url: String,
    pub env: AppEnv,
    pub enclave: Option<EnclaveConfig>,
    pub verified_checks: BTreeSet<CheckKind>,
    pub result_retention_days: u32,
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
        let result_retention_days =
            parse_retention_days(lookup("RESULT_RETENTION_DAYS").as_deref())?;

        Ok(Self {
            database_url,
            env,
            enclave,
            verified_checks,
            result_retention_days,
        })
    }

    pub fn result_retention(&self) -> time::Duration {
        time::Duration::days(i64::from(self.result_retention_days))
    }
}

pub fn parse_verified_checks(raw: Option<&str>) -> Result<BTreeSet<CheckKind>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(CheckKind::ALL.into_iter().collect());
    };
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
}
