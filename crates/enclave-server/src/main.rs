#![forbid(unsafe_code)]

mod api;
mod dev;
mod local;

use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use enclave::{
    CodefConfig, CodefEnv, CodefProvider, DEFAULT_REPORT_TTL_SECS, FakeProvider, Provider,
    SessionStore,
};

use crate::api::{EnclaveRateLimiter, EnclaveState, WebSessions};
use crate::local::KeySource;
use zeroize::Zeroizing;

enum ProviderKind {
    Fake,
    CodefSandbox,
    Codef,
}

struct ServeArgs {
    listen: SocketAddr,
    provider: ProviderKind,
    keys: KeySource,
    table: Option<PathBuf>,
    report_ttl_secs: i64,
    app_origin: Option<String>,
    is_prod: bool,
}

const MAX_REPORT_TTL_SECS: i64 = 365 * 86_400;

const USAGE: &str = "\
Usage:
  verify-enclave serve --provider <fake|codef-sandbox|codef> [options]

Options:
  --listen <addr>        Bind address (default: 127.0.0.1:4000)
  --provider <name>      Auth provider (fake, codef-sandbox, or codef)
  --keys <spec>          ephemeral (default in dev) or file:<path>
  --table <path>         Percentile table JSON (default: embedded KOSIS table)
  --report-ttl <dur>     Report token TTL e.g. 24h, 7d (default: 24h)
  --app-origin <origin>  Allowed app origin for return_url (or APP_ORIGIN env)
  -h, --help             Show this help message
";

enum CliCommand {
    Help,
    Serve(ServeArgs),
}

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

fn parse_cli(
    mut raw: impl Iterator<Item = String>,
    env_app_origin: Option<String>,
    env_verify_env: Option<String>,
) -> Result<CliCommand, &'static str> {
    let is_prod = match env_verify_env
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None | Some("development") => false,
        Some("production") => true,
        Some(_) => return Err("invalid_verify_env"),
    };

    let Some(cmd) = raw.next() else {
        return Err("usage");
    };
    if matches!(cmd.as_str(), "-h" | "--help") {
        return Ok(CliCommand::Help);
    }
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
        if matches!(arg.as_str(), "-h" | "--help") {
            return Ok(CliCommand::Help);
        }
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
                    "codef-sandbox" => provider = Some(ProviderKind::CodefSandbox),
                    "codef" => provider = Some(ProviderKind::Codef),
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
    if is_prod {
        match app_origin.as_deref() {
            None => return Err("missing_app_origin_in_production"),
            Some(origin) if !origin.starts_with("https://") => {
                return Err("insecure_app_origin_in_production");
            }
            Some(_) => {}
        }
        if matches!(keys, KeySource::Ephemeral) {
            return Err("ephemeral_keys_forbidden_in_production");
        }
        if matches!(provider, ProviderKind::Fake) {
            return Err("fake_provider_forbidden_in_production");
        }
        if matches!(provider, ProviderKind::CodefSandbox) {
            return Err("codef_sandbox_forbidden_in_production");
        }
    }
    Ok(CliCommand::Serve(ServeArgs {
        listen,
        provider,
        keys,
        table,
        report_ttl_secs,
        app_origin,
        is_prod,
    }))
}

#[cfg(test)]
fn parse_args_with_env(
    raw: impl Iterator<Item = String>,
    env_app_origin: Option<String>,
) -> Result<ServeArgs, &'static str> {
    match parse_cli(raw, env_app_origin, None)? {
        CliCommand::Serve(args) => Ok(args),
        CliCommand::Help => Err("help"),
    }
}

#[cfg(test)]
fn parse_args(raw: impl Iterator<Item = String>) -> Result<ServeArgs, &'static str> {
    parse_args_with_env(raw, None)
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {
        let _ = std::io::stderr().write_all(b"enclave panic\n");
    }));

    let args = match parse_cli(
        std::env::args().skip(1),
        std::env::var("APP_ORIGIN").ok(),
        std::env::var("VERIFY_ENV").ok(),
    ) {
        Ok(CliCommand::Help) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(CliCommand::Serve(args)) => args,
        Err(code) => {
            eprintln!("verify-enclave: {code}");
            if matches!(code, "usage" | "missing_provider") {
                eprint!("\n{USAGE}");
            }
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

    struct LoadedProvider {
        provider: Arc<dyn Provider>,
        dev_fake: Option<Arc<FakeProvider>>,
        codef: Option<Arc<CodefProvider>>,
    }

    let loaded = match args.provider {
        ProviderKind::Fake => {
            let fake = Arc::new(FakeProvider::new());
            LoadedProvider {
                provider: fake.clone(),
                dev_fake: Some(fake),
                codef: None,
            }
        }
        ProviderKind::CodefSandbox | ProviderKind::Codef => {
            let forced_env =
                matches!(args.provider, ProviderKind::CodefSandbox).then_some(CodefEnv::Sandbox);
            let checks_require_full_docs =
                std::env::var("VERIFIED_CHECKS").ok().is_some_and(|raw| {
                    raw.split(',').any(|part| {
                        let item = part.trim();
                        item.eq_ignore_ascii_case("local_tax")
                            || item.eq_ignore_ascii_case("health_insurance")
                    })
                });
            let one_shot = matches!(args.provider, ProviderKind::Codef)
                && std::env::var("CODEF_FULL_DOCS").as_deref() != Ok("1")
                && !checks_require_full_docs;
            let advisory_national_tax = one_shot
                && std::env::var("CODEF_ADVISORY_NATIONAL_TAX").as_deref() == Ok("1")
                && std::env::var("CODEF_SKIP_TAX_CERT").as_deref() != Ok("1");
            let skip_tax_cert = one_shot
                && !advisory_national_tax
                && (std::env::var("CODEF_SKIP_TAX_CERT").as_deref() == Ok("1")
                    || std::env::var("VERIFIED_CHECKS")
                        .ok()
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("none")));
            let cfg = match CodefConfig::from_env(
                |name| std::env::var(name).ok(),
                forced_env,
                args.is_prod,
            ) {
                Ok(cfg) => cfg
                    .with_one_shot_hometax(one_shot)
                    .with_skip_tax_cert(skip_tax_cert)
                    .with_advisory_national_tax(advisory_national_tax),
                Err(code) => {
                    eprintln!("verify-enclave: {code}");
                    return ExitCode::from(2);
                }
            };
            let codef = match CodefProvider::new(cfg) {
                Ok(p) => Arc::new(p),
                Err(code) => {
                    eprintln!("verify-enclave: {code}");
                    return ExitCode::FAILURE;
                }
            };
            LoadedProvider {
                provider: codef.clone(),
                dev_fake: None,
                codef: Some(codef),
            }
        }
    };
    let codef_provider = loaded.codef;

    let sessions = Arc::new(SessionStore::new(
        loaded.provider,
        Arc::clone(&table),
        SessionStore::DEFAULT_LIMITS,
    ));
    let internal_token = std::env::var("ENCLAVE_INTERNAL_TOKEN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .map(Zeroizing::new);
    let enclave_origin = std::env::var("ENCLAVE_ORIGIN")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .and_then(|v| api::normalize_origin(&v));
    let state = Arc::new(EnclaveState {
        keys,
        table,
        sessions,
        web_sessions: Arc::new(WebSessions::new()),
        report_ttl_secs: args.report_ttl_secs,
        dev_fake: loaded.dev_fake,
        codef: codef_provider.clone(),
        app_origin: args.app_origin,
        enclave_origin,
        internal_token,
        rate_limiter: Arc::new(EnclaveRateLimiter::new()),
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
        Ok(()) => {
            if let Some(codef) = codef_provider {
                eprintln!("verify-enclave: codef_calls={}", codef.call_count());
            }
            ExitCode::SUCCESS
        }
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

    #[test]
    fn help_flag_returns_help_command_and_production_mode_fails_closed() {
        assert!(matches!(
            parse_cli(["--help"].into_iter().map(str::to_owned), None, None),
            Ok(CliCommand::Help)
        ));
        assert!(matches!(
            parse_cli(["serve", "-h"].into_iter().map(str::to_owned), None, None),
            Ok(CliCommand::Help)
        ));
        assert_eq!(
            parse_cli(
                ["serve", "--provider", "fake"]
                    .into_iter()
                    .map(str::to_owned),
                None,
                Some("staging".to_owned()),
            )
            .err(),
            Some("invalid_verify_env")
        );
        assert_eq!(
            parse_cli(
                ["serve", "--provider", "fake"]
                    .into_iter()
                    .map(str::to_owned),
                None,
                Some("production".to_owned()),
            )
            .err(),
            Some("missing_app_origin_in_production")
        );
        assert_eq!(
            parse_cli(
                [
                    "serve",
                    "--provider",
                    "fake",
                    "--app-origin",
                    "http://verify.co",
                ]
                .into_iter()
                .map(str::to_owned),
                None,
                Some("production".to_owned()),
            )
            .err(),
            Some("insecure_app_origin_in_production")
        );
        assert_eq!(
            parse_cli(
                [
                    "serve",
                    "--provider",
                    "fake",
                    "--app-origin",
                    "https://verify.co",
                ]
                .into_iter()
                .map(str::to_owned),
                None,
                Some("production".to_owned()),
            )
            .err(),
            Some("ephemeral_keys_forbidden_in_production")
        );
        assert_eq!(
            parse_cli(
                [
                    "serve",
                    "--provider",
                    "fake",
                    "--keys",
                    "file:/tmp/dev.keys",
                ]
                .into_iter()
                .map(str::to_owned),
                Some("https://verify.co".to_owned()),
                Some("production".to_owned()),
            )
            .err(),
            Some("fake_provider_forbidden_in_production")
        );
        assert_eq!(
            parse_cli(
                [
                    "serve",
                    "--provider",
                    "codef-sandbox",
                    "--keys",
                    "file:/tmp/dev.keys",
                ]
                .into_iter()
                .map(str::to_owned),
                Some("https://verify.co".to_owned()),
                Some("production".to_owned()),
            )
            .err(),
            Some("codef_sandbox_forbidden_in_production")
        );
        assert!(matches!(
            parse_cli(
                [
                    "serve",
                    "--provider",
                    "codef",
                    "--keys",
                    "file:/tmp/prod.keys",
                ]
                .into_iter()
                .map(str::to_owned),
                Some("https://verify.co".to_owned()),
                Some("production".to_owned()),
            ),
            Ok(CliCommand::Serve(ServeArgs {
                provider: ProviderKind::Codef,
                is_prod: true,
                ..
            }))
        ));
    }
}
