use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use engine::{
    MissingSegment, PartnerInput, PercentileTable, PrivateResult, SharedReport, private_result,
    shared_report,
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_TABLE: &str = "fixtures/mdis/synthetic-table.json";

#[derive(Debug, Args)]
pub struct EngineArgs {
    /// Couple fixture: {"a": PartnerInput, "b": PartnerInput}.
    pub fixture: PathBuf,
    /// Percentile table. Defaults to $TABLE_PATH, then fixtures/mdis/synthetic-table.json.
    #[arg(long)]
    pub table: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Couple {
    pub a: PartnerInput,
    pub b: PartnerInput,
}

#[derive(Debug, Serialize)]
pub struct Side {
    pub private: PrivateResult,
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub a: Side,
    pub b: Side,
    pub shared: SharedReport,
}

pub fn run(args: &EngineArgs) -> ExitCode {
    let result = load(&args.fixture, args.table.as_deref()).and_then(|(couple, table)| {
        let output = evaluate(&couple, &table).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&output).map_err(|e| e.to_string())
    });
    match result {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("verify engine: {err}");
            ExitCode::FAILURE
        }
    }
}

pub fn evaluate(couple: &Couple, table: &PercentileTable) -> Result<Output, MissingSegment> {
    Ok(Output {
        a: Side {
            private: private_result(&couple.a, table)?,
        },
        b: Side {
            private: private_result(&couple.b, table)?,
        },
        shared: shared_report(&couple.a, &couple.b, table)?,
    })
}

/// Reads the fixture and the table: `--table`, else $TABLE_PATH, else the synthetic table.
pub fn load(fixture: &Path, table: Option<&Path>) -> Result<(Couple, PercentileTable), String> {
    let table = table.map(Path::to_path_buf).unwrap_or_else(|| {
        std::env::var_os("TABLE_PATH")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_TABLE), PathBuf::from)
    });
    Ok((read_json(fixture)?, read_json(&table)?))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
