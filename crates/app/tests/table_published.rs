//! `verify table published`: the committed published figures rebuild the committed table, each
//! segment's median lands on its 50th cutoff, and a figure the curve cannot meet writes nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use engine::{Method, PercentileTable, SegmentKey};
use verify::table::published::{self, Published, PublishedError};

fn repo(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
}

const FIGURES: &str = "tables/published/2026.toml";
const TABLE: &str = "tables/kosis-2026.json";

fn figures() -> String {
    fs::read_to_string(repo(FIGURES)).unwrap()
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

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("verify-published-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the committed figures with one replacement into `dir` and runs the command on them.
fn run_changed(dir: &Path, from: &str, to: &str) -> (Output, PathBuf) {
    let text = figures();
    assert!(text.contains(from), "the figures have no {from:?}");
    let input = dir.join("figures.toml");
    fs::write(&input, text.replacen(from, to, 1)).unwrap();
    let out = dir.join("table.json");
    let output = verify(&[
        "table",
        "published",
        input.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    (output, out)
}

#[test]
fn the_figures_rebuild_the_committed_table() {
    let built = published::build(&Published::parse(&figures()).unwrap()).unwrap();
    assert!(built.report.passed());
    assert_eq!(built.json, fs::read_to_string(repo(TABLE)).unwrap());
    assert_eq!(built.table.method(), Method::PublishedScaled);

    let dir = scratch("cli");
    let out = dir.join("t.json");
    let run = verify(&[
        "table",
        "published",
        repo(FIGURES).to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let printed = text(&run);
    assert!(run.status.success(), "{printed}");
    assert!(printed.starts_with("check passed"), "{printed}");
    assert!(printed.contains("P95"), "{printed}");
    assert_eq!(fs::read_to_string(out).unwrap(), built.json);
}

/// Each segment curve holds its published median exactly, so the median is the 50th cutoff.
#[test]
fn each_segment_median_is_its_fiftieth_cutoff() {
    let table: PercentileTable =
        serde_json::from_str(&fs::read_to_string(repo(TABLE)).unwrap()).unwrap();
    let medians: toml::Table = toml::from_str(&figures()).unwrap();
    let segments = medians["segments"].as_array().unwrap();
    let mut checked = 0;
    for (key, cutoffs) in table.segments() {
        let age_from = match key {
            SegmentKey::Single { age_from, .. } => age_from,
            SegmentKey::Couple {
                householder_age_from,
                ..
            } => householder_age_from,
        };
        let household = match key {
            SegmentKey::Single { .. } => "single",
            SegmentKey::Couple { .. } => "householder_age",
        };
        let figure = segments
            .iter()
            .find(|s| {
                s["household"].as_str() == Some(household)
                    && s["age_from"].as_integer() == Some(i64::from(age_from))
            })
            .unwrap();
        let median = figure["median_manwon"].as_integer().unwrap() * 10_000;
        assert_eq!(cutoffs[49].0, median, "{key}");
        checked += 1;
    }
    assert_eq!(checked, 7);
}

#[test]
fn a_mean_the_curve_cannot_meet_writes_nothing() {
    let dir = scratch("mean");
    let (run, out) = run_changed(&dir, "value_manwon = 49799", "value_manwon = 52000");
    let printed = text(&run);
    assert!(!run.status.success(), "{printed}");
    assert!(printed.contains("check FAILED"), "{printed}");
    assert!(
        printed.contains("mean: curve 49,856 만원, published 52,000 만원"),
        "{printed}"
    );
    assert!(!out.exists());
}

#[test]
fn a_segment_whose_mean_is_near_its_median_is_a_narrow_tier() {
    let dir = scratch("narrow");
    let (run, out) = run_changed(&dir, "mean_manwon = 8417", "mean_manwon = 4700");
    let printed = text(&run);
    assert!(!run.status.success(), "{printed}");
    assert!(
        printed.contains(
            "segment 29세 이하: the Prime tier is 2800000 won wide, under the minimum 10000000"
        ),
        "{printed}"
    );
    assert!(!out.exists());
}

#[test]
fn decile_boundaries_out_of_order_are_named() {
    let dir = scratch("knots");
    let (run, out) = run_changed(&dir, "[1280, 5333,", "[5333, 1280,");
    let printed = text(&run);
    assert!(!run.status.success(), "{printed}");
    assert!(printed.contains("knot out of order"), "{printed}");
    assert!(!out.exists());
}

#[test]
fn a_figure_without_its_source_is_refused() {
    let text = figures().replacen(
        "read_on = \"2026-12-11\"\n\n[mean]",
        "read_on = \"\"\n\n[mean]",
        1,
    );
    let err = Published::parse(&text).unwrap_err();
    assert!(err.contains("deciles: read_on"), "{err}");
}

#[test]
fn an_attribution_url_without_a_table_id_is_refused() {
    let text = figures().replacen("orgId=101&tblId=DT_1HDAAA21\"", "orgId=101\"", 1);
    let err = Published::parse(&text).unwrap_err();
    assert!(err.contains("tblId"), "{err}");
}

#[test]
fn a_mean_below_the_median_is_refused() {
    let text = figures().replacen("mean_manwon = 19601", "mean_manwon = 8000", 1);
    let err = published::build(&Published::parse(&text).unwrap())
        .err()
        .unwrap();
    assert!(
        matches!(&err, PublishedError::Segment { label, .. } if label == "1인"),
        "{err}"
    );
}

#[test]
fn a_tolerance_wide_enough_to_pass_anything_is_refused() {
    let text = figures().replacen("mean_manwon = 250", "mean_manwon = 40000", 1);
    let err = Published::parse(&text).unwrap_err();
    assert!(err.contains("5% of the mean"), "{err}");
}

#[test]
fn a_quintile_tolerance_past_five_percent_is_refused() {
    let text = figures().replacen(
        "quintile_mean_permille = 50",
        "quintile_mean_permille = 51",
        1,
    );
    let err = Published::parse(&text).unwrap_err();
    assert!(
        err.contains("0 to 50 permille of each quintile mean"),
        "{err}"
    );
}

/// The tolerance is relative: the lowest quintile, published at 1,287만원, may miss by 64만원.
#[test]
fn each_quintile_is_held_to_five_percent_of_its_own_mean() {
    let built = published::build(&Published::parse(&figures()).unwrap()).unwrap();
    let printed = built.report.to_string();
    assert!(
        printed.contains(
            "quintile 1 mean: curve 1,251 만원, published 1,287 만원, tolerance 64 만원 (5.0%): ok"
        ),
        "{printed}"
    );
    for c in &built.report.comparisons {
        assert!(c.passed(), "{c}");
    }
}

/// The fit depends on the assumed floor: at the earlier -2억 the cubic puts quintile 1 7.7% over.
#[test]
fn the_earlier_floor_misses_the_first_quintile() {
    let dir = scratch("floor");
    let (run, out) = run_changed(&dir, "floor_manwon = -10000", "floor_manwon = -20000");
    let printed = text(&run);
    assert!(!run.status.success(), "{printed}");
    assert!(
        printed.contains("quintile 1 mean: curve 1,386 만원, published 1,287 만원, tolerance 64 만원 (5.0%): MISSED"),
        "{printed}"
    );
    assert!(!out.exists());
}

#[test]
fn a_gap_between_householder_bands_is_refused() {
    let text = figures().replacen("age_from = 30\n", "age_from = 31\n", 1);
    let err = Published::parse(&text).unwrap_err();
    assert!(err.contains("20-29 and 31-39"), "{err}");
}

#[test]
fn a_cutoff_past_the_largest_amount_is_refused() {
    let text = figures().replacen("mean_manwon = 19601", "mean_manwon = 900000000000", 1);
    let err = published::build(&Published::parse(&text).unwrap())
        .err()
        .unwrap();
    assert!(err.to_string().contains("past ₩1조"), "{err}");
}
