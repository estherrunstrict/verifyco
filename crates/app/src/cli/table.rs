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
