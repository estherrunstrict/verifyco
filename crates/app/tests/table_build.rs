//! `verify table`: the synthetic microdata rebuilds the committed table, and a bad input
//! fails the check and blocks the build.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use engine::PercentileTable;
use verify::table::build::{Inputs, build, check, read_layout, synthesize};

const SEED: u64 = 2026;
const ROWS: usize = 4_000;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/mdis")
        .join(name)
}

fn committed_table() -> PercentileTable {
    serde_json::from_str(&fs::read_to_string(fixture("synthetic-table.json")).unwrap()).unwrap()
}

/// A fresh directory holding copies of the layout and published figures.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("verify-table-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for name in ["layout.toml", "published.toml"] {
        fs::copy(fixture(name), dir.join(name)).unwrap();
    }
    dir
}

fn replace_in(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{} has no {from:?}", path.display());
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

fn verify(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_verify"))
        .args(args)
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn synthetic_microdata_builds_the_committed_table() {
    let inputs = Inputs::load(
        &fixture("synthetic-microdata.csv"),
        &fixture("layout.toml"),
        None,
    )
    .unwrap();
    assert!(inputs.thin_segments().is_empty());
    let built = build(&inputs).unwrap();
    assert!(built.report.passed());
    assert_eq!(built.table, committed_table());
    assert_eq!(
        built.json,
        fs::read_to_string(fixture("synthetic-table.json")).unwrap()
    );
}

#[test]
fn committed_microdata_is_what_the_generator_makes() {
    let layout = read_layout(&fixture("layout.toml")).unwrap();
    let synthetic = synthesize(&committed_table(), &layout, ROWS, SEED).unwrap();
    assert_eq!(
        synthetic.csv,
        fs::read_to_string(fixture("synthetic-microdata.csv")).unwrap()
    );
    assert_eq!(
        synthetic.published,
        fs::read_to_string(fixture("published.toml")).unwrap()
    );
}

#[test]
fn a_survey_year_sized_file_rebuilds_the_same_table() {
    let dir = scratch("perf-size");
    let layout = read_layout(&fixture("layout.toml")).unwrap();
    let synthetic = synthesize(&committed_table(), &layout, 20_000, 7).unwrap();
    let csv = dir.join("microdata.csv");
    fs::write(&csv, synthetic.csv).unwrap();
    fs::write(dir.join("published.toml"), synthetic.published).unwrap();
    let inputs = Inputs::load(&csv, &dir.join("layout.toml"), None).unwrap();
    assert_eq!(inputs.households(), 20_000);
    assert!(check(&inputs).passed());
    assert_eq!(build(&inputs).unwrap().table, committed_table());
}

#[test]
fn a_wrong_weight_column_fails_check_and_blocks_build() {
    let dir = scratch("bad-weight");
    replace_in(
        &dir.join("layout.toml"),
        "weight = \"weight\"",
        "weight = \"household_size\"",
    );
    let csv = fixture("synthetic-microdata.csv");
    let layout = dir.join("layout.toml");
    let out = dir.join("table.json");

    let checked = verify(&["table", "check", s(&csv), "--layout", s(&layout)]);
    assert!(!checked.status.success());
    assert!(
        text(&checked).contains("MISS mean net assets"),
        "{}",
        text(&checked)
    );

    let built = verify(&[
        "table",
        "build",
        s(&csv),
        "--layout",
        s(&layout),
        "--out",
        s(&out),
    ]);
    assert!(!built.status.success());
    assert!(
        text(&built).contains("no table written"),
        "{}",
        text(&built)
    );
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        2,
        "only the two copied files remain"
    );
}

#[test]
fn a_published_figure_off_by_more_than_the_tolerance_fails_with_both_values() {
    let dir = scratch("published");
    replace_in(
        &dir.join("published.toml"),
        "value_bp = 851",
        "value_bp = 900",
    );
    let out = verify(&[
        "table",
        "check",
        s(&fixture("synthetic-microdata.csv")),
        "--layout",
        s(&dir.join("layout.toml")),
    ]);
    assert!(!out.status.success());
    let t = text(&out);
    assert!(
        t.contains(
            "MISS share of households at or above ₩1B: expected 9.00% ± 0.01 pp, actual 8.508%"
        ),
        "{t}"
    );
}

#[test]
fn a_renamed_column_needs_only_the_layout() {
    let dir = scratch("rename");
    let csv = dir.join("microdata.csv");
    let original = fs::read_to_string(fixture("synthetic-microdata.csv")).unwrap();
    fs::write(&csv, original.replacen(",net_assets\n", ",순자산\n", 1)).unwrap();
    replace_in(
        &dir.join("layout.toml"),
        "net_assets = \"net_assets\"",
        "net_assets = \"순자산\"",
    );
    let out = dir.join("table.json");
    let built = verify(&[
        "table",
        "build",
        s(&csv),
        "--layout",
        s(&dir.join("layout.toml")),
        "--out",
        s(&out),
    ]);
    assert!(built.status.success(), "{}", text(&built));
    assert_eq!(
        fs::read_to_string(out).unwrap(),
        fs::read_to_string(fixture("synthetic-table.json")).unwrap()
    );
}

#[test]
fn a_missing_column_is_named() {
    let dir = scratch("missing");
    replace_in(
        &dir.join("layout.toml"),
        "householder_birth_year = \"householder_birth_year\"",
        "householder_birth_year = \"birth_year_2026\"",
    );
    let out = verify(&[
        "table",
        "check",
        s(&fixture("synthetic-microdata.csv")),
        "--layout",
        s(&dir.join("layout.toml")),
    ]);
    assert!(!out.status.success());
    assert!(
        text(&out).contains(
            "has no column \"birth_year_2026\", which the layout names for householder_birth_year"
        ),
        "{}",
        text(&out)
    );
}

#[test]
fn a_thin_segment_is_named_with_its_sample_count() {
    let dir = scratch("thin");
    let csv = dir.join("microdata.csv");
    // Keep 10 of the single women aged 20-24 (born 2002-2006).
    let mut kept = 0;
    let lines: Vec<&str> = include_str!("../../../fixtures/mdis/synthetic-microdata.csv")
        .lines()
        .filter(|line| {
            let f: Vec<&str> = line.split(',').collect();
            let target =
                f[2] == "1" && f[3] == "2" && (2002..=2006).contains(&f[4].parse().unwrap_or(0));
            if target {
                kept += 1;
            }
            !target || kept <= 10
        })
        .collect();
    fs::write(&csv, lines.join("\n") + "\n").unwrap();
    let out = verify(&[
        "table",
        "check",
        s(&csv),
        "--layout",
        s(&dir.join("layout.toml")),
    ]);
    assert!(
        text(&out).contains("warning: thin segment: single-person households, female, age 20-24 has 10 sample households (fewer than 30)"),
        "{}",
        text(&out)
    );
}
