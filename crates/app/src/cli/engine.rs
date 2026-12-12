use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use engine::{
    PartnerInput, PercentileTable, PrivateResult, SharedReport, VerifiedInput, private_result,
    shared_report, verified_private_result, verified_report,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_TABLE: &str = "fixtures/mdis/synthetic-table.json";

#[derive(Debug, Args)]
pub struct EngineArgs {
    /// Couple fixture: {"a": PartnerInput, "b": PartnerInput}, or {"a": VerifiedInput,
    /// "b": VerifiedInput} when either partner has "years".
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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedCouple {
    pub a: VerifiedInput,
    pub b: VerifiedInput,
}

/// A couple fixture in either shape.
#[derive(Debug, Clone)]
pub enum Fixture {
    /// Phase 0: one self-typed month each.
    Typed(Couple),
    /// Phase 1: verified years and Clean Pass checks.
    Verified(VerifiedCouple),
}

impl Fixture {
    /// A fixture where either partner has `years` is the verified shape. Parsing it as one
    /// struct, not an untagged enum, keeps the error naming the field.
    fn parse(v: Value) -> Result<Self, serde_json::Error> {
        let verified = ["a", "b"].iter().any(|p| v[p].get("years").is_some());
        if verified {
            serde_json::from_value(v).map(Fixture::Verified)
        } else {
            serde_json::from_value(v).map(Fixture::Typed)
        }
    }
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
    let result = load(&args.fixture, args.table.as_deref()).and_then(|(fixture, table)| {
        let output = evaluate(&fixture, &table)?;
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

/// Both private results and the shared report.
pub fn evaluate(fixture: &Fixture, table: &PercentileTable) -> Result<Output, String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    Ok(match fixture {
        Fixture::Typed(c) => Output {
            a: Side {
                private: private_result(&c.a, table).map_err(|e| err(&e))?,
            },
            b: Side {
                private: private_result(&c.b, table).map_err(|e| err(&e))?,
            },
            shared: shared_report(&c.a, &c.b, table).map_err(|e| err(&e))?,
        },
        Fixture::Verified(c) => Output {
            a: Side {
                private: verified_private_result(&c.a, table).map_err(|e| err(&e))?,
            },
            b: Side {
                private: verified_private_result(&c.b, table).map_err(|e| err(&e))?,
            },
            shared: verified_report(&c.a, &c.b, table).map_err(|e| err(&e))?,
        },
    })
}

/// Reads the fixture and the table: `--table`, else $TABLE_PATH, else the synthetic table.
pub fn load(fixture: &Path, table: Option<&Path>) -> Result<(Fixture, PercentileTable), String> {
    let table = table.map(Path::to_path_buf).unwrap_or_else(|| {
        std::env::var_os("TABLE_PATH")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_TABLE), PathBuf::from)
    });
    let at = |path: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let fixture = Fixture::parse(read_json(fixture)?).map_err(|e| at(fixture, &e))?;
    Ok((fixture, read_json(&table)?))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}
