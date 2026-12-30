//! `verify table ...`: build and check a percentile table from survey microdata.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use engine::PercentileTable;

use crate::table::build::{
    BuildError, CheckReport, Inputs, MIN_SAMPLE, build, check, group, read_layout, synthesize,
    write_atomically,
};
use crate::table::market::{CoupleMarketContext, MarketSnapshot};
use crate::table::published::{self, PublishedError};

#[derive(Debug, Args)]
pub struct TableArgs {
    #[command(subcommand)]
    command: TableCommand,
}

#[derive(Debug, Subcommand)]
enum TableCommand {
    /// Check the microdata, then write the weighted 1% cutoffs per segment. Writes nothing
    /// when the check fails.
    Build {
        csv: PathBuf,
        #[arg(long)]
        layout: PathBuf,
        /// Published figures. Defaults to published.toml beside the layout.
        #[arg(long)]
        published: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Compare the weighted mean net assets and the shares below ₩300M and at or above ₩1B
    /// with the published figures. Exits non-zero on any miss.
    Check {
        csv: PathBuf,
        #[arg(long)]
        layout: PathBuf,
        /// Published figures. Defaults to published.toml beside the layout.
        #[arg(long)]
        published: Option<PathBuf>,
    },
    /// Build a published-scaled table from published KOSIS figures. Writes nothing when the
    /// fitted curve misses the published mean or quintile means.
    Published {
        /// The published figures, such as tables/published/2026.toml.
        figures: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    /// Write synthetic microdata whose weighted cutoffs are exactly those of a table.
    Synth {
        /// The table to reproduce.
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        layout: PathBuf,
        /// Households in the file.
        #[arg(long, default_value_t = 4_000)]
        rows: usize,
        #[arg(long, default_value_t = 2026)]
        seed: u64,
        #[arg(long)]
        out: PathBuf,
        /// Also write the published figures this file produces.
        #[arg(long)]
        published_out: Option<PathBuf>,
    },
    /// Validate a monthly housing & policy market TOML snapshot and print the asset-tier x region audit table.
    MarketCheck {
        /// Path to the monthly market TOML (defaults to embedded tables/market/current.toml).
        path: Option<PathBuf>,
    },
}

pub fn run(args: &TableArgs) -> ExitCode {
    let result = match &args.command {
        TableCommand::Build {
            csv,
            layout,
            published,
            out,
        } => run_build(csv, layout, published.as_deref(), out),
        TableCommand::Check {
            csv,
            layout,
            published,
        } => run_check(csv, layout, published.as_deref()),
        TableCommand::Synth {
            from,
            layout,
            rows,
            seed,
            out,
            published_out,
        } => run_synth(from, layout, *rows, *seed, out, published_out.as_deref()),
        TableCommand::Published { figures, out } => {
            return match run_published(figures, out) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("verify table: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        TableCommand::MarketCheck { path } => {
            return match run_market_check(path.as_deref()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("verify table market-check: {err}");
                    ExitCode::FAILURE
                }
            };
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("verify table: {err}");
            ExitCode::FAILURE
        }
    }
}

fn load(csv: &Path, layout: &Path, published: Option<&Path>) -> Result<Inputs, BuildError> {
    let inputs = Inputs::load(csv, layout, published)?;
    for (segment, n) in inputs.thin_segments() {
        eprintln!(
            "warning: thin segment: {segment} has {n} sample households (fewer than {MIN_SAMPLE})"
        );
    }
    Ok(inputs)
}

fn print_report(report: &CheckReport) {
    println!(
        "{}",
        if report.passed() {
            "check passed"
        } else {
            "check FAILED"
        }
    );
    for r in &report.results {
        println!("  {r}");
    }
    println!(
        "weighted median net assets, all households (not a table segment): {} won",
        group(i128::from(report.all_households_median.0))
    );
}

fn run_check(csv: &Path, layout: &Path, published: Option<&Path>) -> Result<(), BuildError> {
    let report = check(&load(csv, layout, published)?);
    print_report(&report);
    if report.passed() {
        Ok(())
    } else {
        Err(BuildError::CheckFailed(Box::new(report)))
    }
}

fn run_build(
    csv: &Path,
    layout: &Path,
    published: Option<&Path>,
    out: &Path,
) -> Result<(), BuildError> {
    let inputs = load(csv, layout, published)?;
    let built = build(&inputs).inspect_err(|err| {
        if let BuildError::CheckFailed(report) = err {
            print_report(report);
        }
    })?;
    print_report(&built.report);
    write_atomically(out, &built.json)?;
    println!(
        "wrote {}: {} segments from {} households ({} outside every segment)",
        out.display(),
        built.table.segments().count(),
        inputs.households(),
        inputs.outside_segments()
    );
    Ok(())
}

fn run_published(figures: &Path, out: &Path) -> Result<(), PublishedError> {
    let built = published::build(&published::read(figures)?).inspect_err(|err| {
        if let PublishedError::CheckFailed(report) = err {
            print!("{report}");
        }
    })?;
    print!("{}", built.report);
    write_atomically(out, &built.json)?;
    println!(
        "wrote {}: {} segments, method published-scaled",
        out.display(),
        built.table.segments().count()
    );
    Ok(())
}

fn run_synth(
    from: &Path,
    layout: &Path,
    rows: usize,
    seed: u64,
    out: &Path,
    published_out: Option<&Path>,
) -> Result<(), BuildError> {
    let text = fs::read_to_string(from).map_err(|source| BuildError::Io {
        path: from.to_path_buf(),
        source,
    })?;
    let table: PercentileTable = serde_json::from_str(&text)
        .map_err(|e| BuildError::Synth(format!("{}: {e}", from.display())))?;
    let synthetic = synthesize(&table, &read_layout(layout)?, rows, seed)?;
    write_atomically(out, &synthetic.csv)?;
    println!("wrote {}: {rows} households", out.display());
    if let Some(path) = published_out {
        write_atomically(path, &synthetic.published)?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

fn fmt_man_short(man: i64) -> String {
    if man >= 10_000 {
        let hundredths = (man + 50) / 100;
        let whole = hundredths / 100;
        let frac = hundredths % 100;
        if frac == 0 {
            format!("{whole}억")
        } else if frac % 10 == 0 {
            format!("{whole}.{}억", frac / 10)
        } else {
            format!("{whole}.{frac:02}억")
        }
    } else {
        format!("{man}만")
    }
}

fn run_market_check(path: Option<&Path>) -> Result<(), String> {
    let (label, mkt) = match path {
        Some(p) => (p.display().to_string(), MarketSnapshot::read(p)?),
        None => (
            "embedded (tables/market/current.toml)".to_owned(),
            MarketSnapshot::embedded(),
        ),
    };
    let today_kst = time::OffsetDateTime::now_utc()
        .to_offset(time::macros::offset!(+9))
        .date();
    let freshness = if mkt.is_review_overdue(today_kst) {
        "WARNING: past next_review_on (monthly update due)"
    } else {
        "FRESH (within monthly cadence)"
    };
    println!(
        "market check passed: {label}\n  edition: {} | updated_on: {} | next_review_on: {} | status: {freshness}\n  unit: {} | LTV: {}% | mortgage caps: <=15억 {} / 15~25억 {} / >25억 {}",
        mkt.meta.edition,
        mkt.meta.updated_on,
        mkt.meta.next_review_on,
        mkt.meta.unit_area_label,
        mkt.regulation.metro_first_time_ltv_pct,
        fmt_man_short(mkt.regulation.mortgage_cap_tier1_limit_manwon),
        fmt_man_short(mkt.regulation.mortgage_cap_tier2_limit_manwon),
        fmt_man_short(mkt.regulation.mortgage_cap_tier3_limit_manwon),
    );
    println!("\n[1] Progressive Budget Allocation Audit");
    for asset_man in [
        5_000, 10_000, 20_000, 32_500, 50_000, 80_000, 120_000, 180_000,
    ] {
        let s = mkt.allocate_couple_budget(asset_man);
        println!(
            "  자산 {:>6} -> 주거 {:>6} ({:>2}%) | 예식 {:>5} ({:>2}%) | 비상금 {:>5} ({:>2}%)",
            fmt_man_short(asset_man),
            fmt_man_short(s.housing_manwon),
            s.housing_pct,
            fmt_man_short(s.wedding_manwon),
            s.wedding_pct,
            fmt_man_short(s.reserve_manwon),
            s.reserve_pct,
        );
    }
    println!(
        "\n[2] 6-Region Jeonse / Purchase Matrix (sample couple: 합산 연소득 ~1.1억, DSR 주기형 ~6.5억)"
    );
    for asset_man in [10_000, 25_000, 40_000, 60_000, 100_000, 180_000] {
        let split = mkt.allocate_couple_budget(asset_man);
        let ctx = CoupleMarketContext {
            asset_mid_manwon: asset_man,
            housing_own_cap_manwon: split.housing_manwon,
            recommended_wedding_manwon: split.wedding_manwon,
            recommended_reserve_manwon: split.reserve_manwon,
            combined_gross_mid_manwon: 11_000,
            existing_debt_annual_manwon: 0,
            dsr_periodic_mid_manwon: 65_000,
            beotimmok_eligible: asset_man <= mkt.policy_loans.beotimmok_net_asset_cap_manwon,
            didimdol_eligible: false,
            bogeumjari_eligible: true,
            newborn_eligible: asset_man <= mkt.policy_loans.newborn_buy_net_asset_cap_manwon,
        };
        let (best_idx, rows) = mkt.evaluate_all_regions(&ctx);
        let summary: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let star = if i == best_idx { "*" } else { "" };
                format!("{}{}:{}", star, r.chip, r.verdict.badge_label())
            })
            .collect();
        println!(
            "  자산 {:>6} (주거가용 {:>6}) -> {}",
            fmt_man_short(asset_man),
            fmt_man_short(split.housing_manwon),
            summary.join(" | ")
        );
    }
    println!(
        "\n[3] Starter & Public-Rental Stepping-Stone Audit (합산 연소득 ~7,200만, 월 순저축 ~250만)"
    );
    for asset_man in [0, 3_000, 6_000, 9_000, 12_000] {
        let split = mkt.allocate_couple_budget(asset_man);
        let ctx = CoupleMarketContext {
            asset_mid_manwon: asset_man,
            housing_own_cap_manwon: split.housing_manwon,
            recommended_wedding_manwon: split.wedding_manwon,
            recommended_reserve_manwon: split.reserve_manwon,
            combined_gross_mid_manwon: 7_200,
            existing_debt_annual_manwon: 0,
            dsr_periodic_mid_manwon: 38_000,
            beotimmok_eligible: true,
            didimdol_eligible: true,
            bogeumjari_eligible: true,
            newborn_eligible: true,
        };
        let (_, rows) = mkt.evaluate_all_regions(&ctx);
        let ladder = mkt.evaluate_starter_ladder(&ctx, &rows, 250);
        println!(
            "  자산 {:>6} (주거가용 {:>6}) -> 1순위: {} | 수도권 24평까지 +{} ({:?}개월) | 서울 24평까지 +{} ({:?}개월)",
            fmt_man_short(asset_man),
            fmt_man_short(split.housing_manwon),
            ladder.recommended_track_name,
            fmt_man_short(ladder.metro_24py_shortfall_manwon),
            ladder.metro_24py_months,
            fmt_man_short(ladder.seoul_24py_shortfall_manwon),
            ladder.seoul_24py_months,
        );
    }
    Ok(())
}
