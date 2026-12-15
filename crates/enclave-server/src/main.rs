#![forbid(unsafe_code)]

mod api;
mod dev;
mod local;

use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use enclave::{DEFAULT_REPORT_TTL_SECS, FakeProvider, Provider, SessionStore};

use crate::api::{EnclaveState, WebSessions};
use crate::local::KeySource;

enum ProviderKind {
    Fake,
}

struct ServeArgs {
    listen: SocketAddr,
    provider: ProviderKind,
    keys: KeySource,
    table: Option<PathBuf>,
    report_ttl_secs: i64,
    app_origin: Option<String>,
}

const MAX_REPORT_TTL_SECS: i64 = 365 * 86_400;

fn parse_duration_secs(raw: &str) -> Option<i64> {
    let (digits, mult) = if let Some(s) = raw.strip_suffix('s') {
        (s, 1_i64)
    } else if let Some(m) = raw.strip_suffix('m') {
        (m, 60_i64)
    } else if let Some(h) = raw.strip_suffix('h') {
        (h, 3600_i64)
    } else {
        (raw.strip_suffix('d')?, 86_400_i64)
    };
    let n: i64 = digits.parse().ok()?;
    let secs = n.checked_mul(mult)?;
    (1..=MAX_REPORT_TTL_SECS).contains(&secs).then_some(secs)
}

fn parse_args_with_env(
    mut raw: impl Iterator<Item = String>,
    env_app_origin: Option<String>,
) -> Result<ServeArgs, &'static str> {
    let Some(cmd) = raw.next() else {
        return Err("usage");
    };
    if cmd != "serve" {
        return Err("usage");
    }

    let mut listen: SocketAddr = "127.0.0.1:4000".parse().expect("valid default addr");
    let mut provider: Option<ProviderKind> = None;
    let mut keys = KeySource::Ephemeral;
    let mut table: Option<PathBuf> = None;
    let mut report_ttl_secs = DEFAULT_REPORT_TTL_SECS;
    let mut app_origin_raw: Option<String> = env_app_origin.filter(|v| !v.trim().is_empty());

    while let Some(arg) = raw.next() {
        let mut next_val = || raw.next().ok_or("missing_flag_value");
        match arg.as_str() {
            "--listen" => {
                let v = next_val()?;
                listen = v.parse().map_err(|_| "invalid_listen")?;
            }
            "--provider" => {
                let v = next_val()?;
                match v.as_str() {
                    "fake" => provider = Some(ProviderKind::Fake),
                    _ => return Err("unsupported_provider"),
                }
            }
            "--keys" => {
                let v = next_val()?;
                if v == "ephemeral" {
                    keys = KeySource::Ephemeral;
                } else if let Some(path) = v.strip_prefix("file:") {
                    if path.is_empty() {
                        return Err("invalid_keys");
                    }
                    keys = KeySource::File(path.to_owned());
                } else {
                    return Err("invalid_keys");
                }
            }
            "--table" => {
                table = Some(PathBuf::from(next_val()?));
            }
            "--report-ttl" => {
                let v = next_val()?;
                report_ttl_secs = parse_duration_secs(&v).ok_or("invalid_report_ttl")?;
            }
            "--app-origin" => {
                app_origin_raw = Some(next_val()?);
            }
            _ => return Err("unknown_flag"),
        }
    }

    let provider = provider.ok_or("missing_provider")?;
    let app_origin = match app_origin_raw {
        Some(raw) => Some(api::normalize_origin(&raw).ok_or("invalid_app_origin")?),
        None => None,
    };
    Ok(ServeArgs {
        listen,
        provider,
        keys,
        table,
        report_ttl_secs,
        app_origin,
    })
}

#[cfg(test)]
fn parse_args(raw: impl Iterator<Item = String>) -> Result<ServeArgs, &'static str> {
    parse_args_with_env(raw, None)
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {
        let _ = std::io::stderr().write_all(b"enclave panic\n");
    }));

    let args = match parse_args_with_env(std::env::args().skip(1), std::env::var("APP_ORIGIN").ok())
    {
        Ok(args) => args,
        Err(code) => {
            eprintln!("verify-enclave: {code}");
            return ExitCode::from(2);
        }
    };

    let keys = match local::load_keys(&args.keys) {
        Ok(keys) => Arc::new(keys),
        Err(code) => {
            eprintln!("verify-enclave: {code}");
            return ExitCode::FAILURE;
        }
    };

    let table = match local::load_table(args.table.as_deref()) {
        Ok(table) => Arc::new(table),
        Err(code) => {
            eprintln!("verify-enclave: {code}");
            return ExitCode::FAILURE;
        }
    };

    let (provider, dev_fake): (Arc<dyn Provider>, Option<Arc<FakeProvider>>) = match args.provider {
        ProviderKind::Fake => {
            let fake = Arc::new(FakeProvider::new());
            (fake.clone(), Some(fake))
        }
    };

    let sessions = Arc::new(SessionStore::new(
        provider,
        Arc::clone(&table),
        SessionStore::DEFAULT_LIMITS,
    ));
    let state = Arc::new(EnclaveState {
        keys,
        table,
        sessions,
        web_sessions: Arc::new(WebSessions::new()),
        report_ttl_secs: args.report_ttl_secs,
        dev_fake,
        app_origin: args.app_origin,
    });

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => {
            eprintln!("verify-enclave: runtime_failed");
            return ExitCode::FAILURE;
        }
    };

    match runtime.block_on(local::serve(args.listen, state)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("verify-enclave: {code}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations_and_rejects_zero() {
        assert_eq!(parse_duration_secs("5s"), Some(5));
        assert_eq!(parse_duration_secs("10m"), Some(600));
        assert_eq!(parse_duration_secs("24h"), Some(86_400));
        assert_eq!(parse_duration_secs("7d"), Some(604_800));
        assert_eq!(parse_duration_secs("0s"), None);
        assert_eq!(parse_duration_secs("400d"), None);
        assert_eq!(parse_duration_secs("24x"), None);
    }

    #[test]
    fn requires_explicit_provider_flag() {
        assert_eq!(
            parse_args(
                ["serve", "--keys", "ephemeral"]
                    .into_iter()
                    .map(str::to_owned)
            )
            .err(),
            Some("missing_provider")
        );
    }

    #[test]
    fn parses_boot_recipe_flags() {
        let args = parse_args(
            [
                "serve",
                "--listen",
                "127.0.0.1:4123",
                "--provider",
                "fake",
                "--keys",
                "file:/tmp/dev.keys",
                "--table",
                "fixtures/mdis/synthetic-table.json",
                "--report-ttl",
                "5s",
            ]
            .into_iter()
            .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(args.listen.port(), 4123);
        assert_eq!(args.report_ttl_secs, 5);
        assert!(matches!(args.keys, KeySource::File(_)));
        assert!(args.table.is_some());
        assert_eq!(args.app_origin, None);
    }

    #[test]
    fn parses_app_origin_from_flag_or_env_and_rejects_invalid() {
        let from_env = parse_args_with_env(
            ["serve", "--provider", "fake"]
                .into_iter()
                .map(str::to_owned),
            Some("https://verify.co/".to_owned()),
        )
        .unwrap();
        assert_eq!(from_env.app_origin.as_deref(), Some("https://verify.co"));

        let from_flag = parse_args_with_env(
            [
                "serve",
                "--provider",
                "fake",
                "--app-origin",
                "http://127.0.0.1:3000/",
            ]
            .into_iter()
            .map(str::to_owned),
            Some("https://verify.co".to_owned()),
        )
        .unwrap();
        assert_eq!(
            from_flag.app_origin.as_deref(),
            Some("http://127.0.0.1:3000")
        );

        assert_eq!(
            parse_args_with_env(
                [
                    "serve",
                    "--provider",
                    "fake",
                    "--app-origin",
                    "https://verify.co/path"
                ]
                .into_iter()
                .map(str::to_owned),
                None,
            )
            .err(),
            Some("invalid_app_origin")
        );
    }
}
