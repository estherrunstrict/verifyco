use std::hint::black_box;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Subcommand;

use super::engine::{evaluate, load};
use crate::rooms::BaseLevel;

const DEFAULT_FIXTURE: &str = "fixtures/engine/couple-a.json";

/// The p95 limit from the plan's perf rule.
const ENGINE_P95_LIMIT: Duration = Duration::from_millis(1);

#[derive(Debug, Subcommand)]
pub enum BenchTarget {
    /// Time both private results plus the shared report on one fixture, in either shape.
    Engine {
        /// The couple fixture. Defaults to fixtures/engine/couple-a.json.
        #[arg(conflicts_with = "fixture_flag")]
        fixture: Option<PathBuf>,
        /// The same as the positional fixture.
        #[arg(long = "fixture", id = "fixture_flag")]
        fixture_flag: Option<PathBuf>,
        #[arg(long)]
        table: Option<PathBuf>,
        #[arg(long, default_value_t = 10_000)]
        runs: usize,
    },
    /// Open rooms on Postgres and time the second submit. Needs DATABASE_URL.
    Room {
        #[arg(long, default_value_t = 500)]
        rooms: usize,
        #[arg(long, default_value = "SELF_TYPED")]
        level: BaseLevel,
    },
    /// Send signed payment webhooks and report p95 latency. Needs DATABASE_URL.
    Pay {
        #[arg(long, default_value_t = 1000)]
        webhooks: usize,
    },
}

impl BenchTarget {
    /// Whether the target reads DATABASE_URL, so `main` loads the config first.
    pub fn needs_database(&self) -> bool {
        matches!(self, BenchTarget::Room { .. } | BenchTarget::Pay { .. })
    }
}

pub fn run(target: &BenchTarget) -> ExitCode {
    match target {
        BenchTarget::Engine {
            fixture,
            fixture_flag,
            table,
            runs,
        } => {
            let fixture = fixture
                .as_ref()
                .or(fixture_flag.as_ref())
                .map_or_else(|| PathBuf::from(DEFAULT_FIXTURE), PathBuf::clone);
            engine(&fixture, table.as_deref(), *runs)
        }
        BenchTarget::Room { .. } | BenchTarget::Pay { .. } => {
            eprintln!("verify bench: database benchmark runs from main");
            ExitCode::FAILURE
        }
    }
}

fn engine(fixture: &std::path::Path, table: Option<&std::path::Path>, runs: usize) -> ExitCode {
    let (fixture, table) = match load(fixture, table) {
        Ok(loaded) => loaded,
        Err(err) => {
            eprintln!("verify bench: {err}");
            return ExitCode::FAILURE;
        }
    };
    let once = || black_box(evaluate(black_box(&fixture), &table));
    if let Err(err) = once() {
        eprintln!("verify bench: {err}");
        return ExitCode::FAILURE;
    }
    let runs = runs.max(1);
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            let _ = once();
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    let at = |q: usize| times[(runs * q).div_ceil(100).saturating_sub(1)];
    let p95 = at(95);
    let verdict = if p95 <= ENGINE_P95_LIMIT {
        "pass"
    } else {
        "FAIL"
    };
    println!(
        "bench engine: {runs} runs, p50 {:?}, p95 {p95:?}, p99 {:?}, max {:?}; rule p95 <= 1ms: {verdict}",
        at(50),
        at(99),
        times[runs - 1],
    );
    if p95 <= ENGINE_P95_LIMIT {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
