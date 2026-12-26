//! Fetches one synthetic persona through `FakeProvider` with immediate approval and prints its
//! `VerifiedInput` as JSON. Net assets and the three answers are fixed placeholders.
//!
//! `cargo run -q -p enclave --example fake_fetch -- <persona> [--timeout 2s] [--debug]
//! [--bench N] [--fixture PATH] [--today YYYY-MM-DD]`

use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use enclave::{
    Answers, AuthMethod, BirthDate, Carrier, CivilDate, FakeProvider, Identity, Provider, Secret,
    TaxYears, VerifiedInput, to_verified_input,
};
use engine::{AllowanceToParents, NetAssets, OtherTransfers, RentByTransfer};

struct Args {
    persona: String,
    timeout: Option<Duration>,
    debug: bool,
    bench: Option<usize>,
    fixture: Option<String>,
    today: Option<CivilDate>,
}

fn usage() -> String {
    "usage: fake_fetch <persona> [--timeout 2s|500ms] [--debug] [--bench N] [--fixture PATH] \
     [--today YYYY-MM-DD]"
        .to_owned()
}

fn parse_duration(s: &str) -> Option<Duration> {
    if let Some(ms) = s.strip_suffix("ms") {
        return ms.parse().ok().map(Duration::from_millis);
    }
    s.strip_suffix('s')?
        .parse()
        .ok()
        .map(Duration::from_secs_f64)
}

fn parse_date(s: &str) -> Option<CivilDate> {
    let mut parts = s.splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    CivilDate::new(year, month, day)
}

fn parse(mut raw: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args {
        persona: String::new(),
        timeout: None,
        debug: false,
        bench: None,
        fixture: None,
        today: None,
    };
    while let Some(arg) = raw.next() {
        let mut value = |name: &str| raw.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--timeout" => {
                let v = value("--timeout")?;
                args.timeout = Some(parse_duration(&v).ok_or(format!("bad --timeout {v}"))?);
            }
            "--debug" => args.debug = true,
            "--bench" => {
                let v = value("--bench")?;
                args.bench = Some(v.parse().map_err(|_| format!("bad --bench {v}"))?);
            }
            "--fixture" => args.fixture = Some(value("--fixture")?),
            "--today" => {
                let v = value("--today")?;
                args.today = Some(parse_date(&v).ok_or(format!("bad --today {v}"))?);
            }
            flag if flag.starts_with("--") => return Err(format!("unknown flag {flag}")),
            persona if args.persona.is_empty() => args.persona = persona.to_owned(),
            extra => return Err(format!("unexpected argument {extra}")),
        }
    }
    if args.persona.is_empty() {
        return Err(usage());
    }
    Ok(args)
}

/// Today in Korea (UTC+9), from the system clock.
fn today_in_korea() -> CivilDate {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = ((secs + 9 * 3600) / 86_400) as i64;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
    CivilDate::new(year, month, day).expect("the clock gives a calendar day")
}

fn identity(persona: &str) -> Secret<Identity> {
    Secret::new(Identity {
        name: format!("테스트 {persona}"),
        birth_date: BirthDate {
            year: 1990,
            month: 1,
            day: 1,
        },
        phone: "01000000000".into(),
        rrn_back: String::new(),
        include_wetax: false,
        carrier: Carrier::Skt,
    })
}

const ANSWERS: Answers = Answers {
    allowance_to_parents: AllowanceToParents::None,
    rent_by_transfer: RentByTransfer::None,
    other_transfers: OtherTransfers::None,
};

const NET_ASSETS_WON: i64 = 150_000_000;

async fn fetch_once(
    provider: &FakeProvider,
    persona: &str,
    years: TaxYears,
    debug: bool,
) -> Result<VerifiedInput, String> {
    let identity = identity(persona);
    if debug {
        println!("identity: {identity:?}");
    }
    let pending = provider
        .start(&identity, AuthMethod::Kakao)
        .await
        .map_err(|e| e.to_string())?;
    provider.approve(pending.handle());
    let scrape = provider
        .fetch(pending, years)
        .await
        .map_err(|e| e.to_string())?;
    if debug {
        println!("scrape: {scrape:?}");
    }
    let net_assets = NetAssets::new(NET_ASSETS_WON).expect("in range");
    to_verified_input(scrape, ANSWERS, net_assets).map_err(|e| e.to_string())
}

async fn run(args: Args) -> ExitCode {
    let mut provider = FakeProvider::new();
    if let Some(timeout) = args.timeout {
        provider = provider.with_timeout(timeout);
    }
    if let Some(path) = &args.fixture {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("fake_fetch: {path}: {err}");
                return ExitCode::FAILURE;
            }
        };
        provider = match provider.with_persona(&args.persona, &text) {
            Ok(provider) => provider,
            Err(err) => {
                eprintln!("fake_fetch: {path}: {err}");
                return ExitCode::FAILURE;
            }
        };
    }
    let years = TaxYears::last_three(args.today.unwrap_or_else(today_in_korea));

    if let Some(runs) = args.bench {
        let mut times = Vec::with_capacity(runs);
        for _ in 0..runs {
            let started = Instant::now();
            if let Err(err) = fetch_once(&provider, &args.persona, years, false).await {
                eprintln!("fake_fetch: {err}");
                return ExitCode::FAILURE;
            }
            times.push(started.elapsed());
        }
        times.sort();
        let at =
            |q: f64| times[((times.len() as f64 * q).ceil() as usize).clamp(1, times.len()) - 1];
        println!(
            "bench: {runs} fetches of {} (start, approve, fetch, to_verified_input), p50 {:?}, p95 {:?}, p99 {:?}, max {:?}",
            args.persona,
            at(0.50),
            at(0.95),
            at(0.99),
            times[times.len() - 1]
        );
        return ExitCode::SUCCESS;
    }

    let started = Instant::now();
    match fetch_once(&provider, &args.persona, years, args.debug).await {
        Ok(input) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&input).expect("serializes")
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!(
                "fake_fetch: {err} after {:.3}s",
                started.elapsed().as_secs_f64()
            );
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("fake_fetch: {err}");
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime starts");
    runtime.block_on(run(args))
}
