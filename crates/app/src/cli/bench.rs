use std::hint::black_box;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Subcommand;
use engine::{private_result, shared_report};

use super::engine::load;

/// The p95 limit from the plan's perf rule.
const ENGINE_P95_LIMIT: Duration = Duration::from_millis(1);

#[derive(Debug, Subcommand)]
pub enum BenchTarget {
    /// Time both private results plus the shared report on one fixture.
    Engine {
        #[arg(default_value = "fixtures/engine/couple-a.json")]
        fixture: PathBuf,
        #[arg(long)]
        table: Option<PathBuf>,
        #[arg(long, default_value_t = 10_000)]
        runs: usize,
    },
    /// Open rooms on Postgres and time the second submit. Needs DATABASE_URL.
    Room {
        #[arg(long, default_value_t = 500)]
        rooms: usize,
    },
}

impl BenchTarget {
    /// Whether the target reads DATABASE_URL, so `main` loads the config first.
    pub fn needs_database(&self) -> bool {
        matches!(self, BenchTarget::Room { .. })
    }
}

pub fn run(target: &BenchTarget) -> ExitCode {
    match target {
        BenchTarget::Engine {
            fixture,
            table,
            runs,
        } => engine(fixture, table.as_deref(), *runs),
        BenchTarget::Room { .. } => {
            eprintln!("verify bench: bench room runs from main with a database");
            ExitCode::FAILURE
        }
    }
}

fn engine(fixture: &std::path::Path, table: Option<&std::path::Path>, runs: usize) -> ExitCode {
    let (couple, table) = match load(fixture, table) {
        Ok(loaded) => loaded,
        Err(err) => {
            eprintln!("verify bench: {err}");
            return ExitCode::FAILURE;
        }
    };
    let once = || {
        black_box((
            private_result(black_box(&couple.a), &table),
            private_result(black_box(&couple.b), &table),
            shared_report(black_box(&couple.a), black_box(&couple.b), &table),
        ))
    };
    if let (Err(err), _, _) | (_, Err(err), _) | (_, _, Err(err)) = once() {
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
