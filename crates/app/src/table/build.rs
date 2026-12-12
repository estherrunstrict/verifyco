//! Builds a `PercentileTable` from survey microdata, and checks the microdata against the
//! published aggregates first. Everything is computed in integers: amounts in won, weights in
//! millionths, so a table built twice from the same file is byte-identical.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use engine::{MAX_AMOUNT, PercentileTable, SegmentKey, Sex, TableError, Won};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A segment with fewer sample households than this gets a warning.
pub const MIN_SAMPLE: usize = 30;
/// Weights are kept as integer millionths.
const WEIGHT_SCALE: u64 = 1_000_000;
const MAN: i64 = 10_000;
const SHARE_BELOW_WON: i64 = 300_000_000;
const SHARE_AT_OR_ABOVE_WON: i64 = 1_000_000_000;
/// Shares are compared in basis points: 10,000 is 100%.
const BP: i128 = 10_000;

/// Where each field lives in one survey year's microdata file, and how to read it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    survey_year: u16,
    reference_date: String,
    source: String,
    /// Won per unit of the net-assets column: 10000 when the file is in 만원.
    amount_unit_won: i64,
    columns: Columns,
    codes: Codes,
    segments: Segments,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Columns {
    net_assets: String,
    weight: String,
    household_size: String,
    householder_sex: String,
    householder_birth_year: String,
    /// Optional. For two-person households the older of the two birth years sets the age,
    /// as the engine does for a couple. An empty cell means the householder's year alone.
    #[serde(default)]
    spouse_birth_year: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Codes {
    male: String,
    female: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Segments {
    /// Inclusive age bands, used for both single-person and two-person households.
    age_bands: Vec<[u8; 2]>,
}

impl Layout {
    pub fn parse(text: &str) -> Result<Self, String> {
        let layout: Layout = toml::from_str(text).map_err(|e| e.to_string())?;
        if layout.amount_unit_won <= 0 {
            return Err("amount_unit_won must be positive".into());
        }
        if layout.codes.male == layout.codes.female {
            return Err("codes.male and codes.female must differ".into());
        }
        if layout.segments.age_bands.is_empty() {
            return Err("segments.age_bands is empty".into());
        }
        Ok(layout)
    }

    /// Table segments in table order: per age band female then male singles, then couples.
    fn keys(&self) -> Vec<SegmentKey> {
        let bands = &self.segments.age_bands;
        let singles = bands.iter().flat_map(|[from, to]| {
            [Sex::Female, Sex::Male].map(|sex| SegmentKey::Single {
                sex,
                age_from: *from,
                age_to: *to,
            })
        });
        let couples = bands.iter().map(|[from, to]| SegmentKey::Couple {
            householder_age_from: *from,
            householder_age_to: *to,
        });
        singles.chain(couples).collect()
    }

    fn band_of(&self, age: i32) -> Option<usize> {
        self.segments
            .age_bands
            .iter()
            .position(|[from, to]| (i32::from(*from)..=i32::from(*to)).contains(&age))
    }
}

/// The published aggregates the microdata must reproduce. For the real survey each figure
/// carries the KOSIS table it was read from and the date it was read.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    mean_net_assets: MeanFigure,
    share_below_300m: ShareFigure,
    share_at_or_above_1b: ShareFigure,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeanFigure {
    value_manwon: i64,
    tolerance_manwon: i64,
    kosis_table: String,
    read_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareFigure {
    /// Basis points: 5640 is 56.40%.
    value_bp: i64,
    tolerance_bp: i64,
    kosis_table: String,
    read_on: String,
}

impl Published {
    pub fn parse(text: &str) -> Result<Self, String> {
        let p: Published = toml::from_str(text).map_err(|e| e.to_string())?;
        let m = &p.mean_net_assets;
        check_source("mean_net_assets", &m.kosis_table, &m.read_on)?;
        if m.tolerance_manwon < 0 {
            return Err("mean_net_assets.tolerance_manwon is negative".into());
        }
        for (name, s) in [
            ("share_below_300m", &p.share_below_300m),
            ("share_at_or_above_1b", &p.share_at_or_above_1b),
        ] {
            check_source(name, &s.kosis_table, &s.read_on)?;
            if !(0..=10_000).contains(&s.value_bp) || s.tolerance_bp < 0 {
                return Err(format!(
                    "{name}: value_bp must be 0..=10000 and tolerance_bp not negative"
                ));
            }
        }
        Ok(p)
    }
}

fn check_source(name: &str, table: &str, read_on: &str) -> Result<(), String> {
    if table.trim().is_empty() {
        return Err(format!("{name}.kosis_table is empty"));
    }
    let b = read_on.as_bytes();
    let date = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    if !date {
        return Err(format!("{name}.read_on {read_on:?} is not YYYY-MM-DD"));
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum BuildError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: {message}")]
    Config { path: PathBuf, message: String },
    #[error("{path} is not UTF-8; convert it first, e.g. iconv -f CP949 -t UTF-8")]
    NotUtf8 { path: PathBuf },
    #[error("{path}: {source}")]
    Csv { path: PathBuf, source: csv::Error },
    #[error("{path} has no column {column:?}, which the layout names for {role}")]
    MissingColumn {
        path: PathBuf,
        role: &'static str,
        column: String,
    },
    #[error("{path} line {line}, column {column:?}: {value:?} {problem}")]
    BadCell {
        path: PathBuf,
        line: u64,
        column: String,
        value: String,
        problem: &'static str,
    },
    #[error("{0} has no sample households")]
    EmptySegment(SegmentKey),
    #[error("check failed: {}; no table written", .0.missed().join(", "))]
    CheckFailed(Box<CheckReport>),
    #[error("{0}")]
    Table(#[from] TableError),
    #[error("{0}")]
    Synth(String),
}

#[derive(Debug, Clone, Copy)]
struct Household {
    /// Net assets in won.
    net: i64,
    /// Weight in millionths.
    weight: u64,
    /// Index into `Inputs::keys`, or `None` for a household outside every segment.
    segment: Option<usize>,
}

/// One microdata file read with its layout and published figures.
#[derive(Debug)]
pub struct Inputs {
    layout: Layout,
    published: Published,
    keys: Vec<SegmentKey>,
    households: Vec<Household>,
}

/// The published figures sit beside the layout unless a path is given.
pub fn published_path(layout: &Path, published: Option<&Path>) -> PathBuf {
    published.map_or_else(
        || layout.with_file_name("published.toml"),
        Path::to_path_buf,
    )
}

fn read_text(path: &Path) -> Result<String, BuildError> {
    let bytes = fs::read(path).map_err(|source| BuildError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    String::from_utf8(bytes).map_err(|_| BuildError::NotUtf8 {
        path: path.to_path_buf(),
    })
}

pub fn read_layout(path: &Path) -> Result<Layout, BuildError> {
    Layout::parse(&read_text(path)?).map_err(|message| BuildError::Config {
        path: path.to_path_buf(),
        message,
    })
}

impl Inputs {
    pub fn load(csv: &Path, layout: &Path, published: Option<&Path>) -> Result<Self, BuildError> {
        let layout_parsed = read_layout(layout)?;
        let published = published_path(layout, published);
        let published =
            Published::parse(&read_text(&published)?).map_err(|message| BuildError::Config {
                path: published.clone(),
                message,
            })?;
        Self::from_text(csv, &read_text(csv)?, layout_parsed, published)
    }

    fn from_text(
        path: &Path,
        text: &str,
        layout: Layout,
        published: Published,
    ) -> Result<Self, BuildError> {
        let csv_err = |source| BuildError::Csv {
            path: path.to_path_buf(),
            source,
        };
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(text.strip_prefix('\u{feff}').unwrap_or(text).as_bytes());
        let header = reader.headers().map_err(csv_err)?.clone();
        let find = |role: &'static str, column: &str| {
            header
                .iter()
                .position(|h| h == column)
                .ok_or_else(|| BuildError::MissingColumn {
                    path: path.to_path_buf(),
                    role,
                    column: column.to_string(),
                })
        };
        let c = &layout.columns;
        let col_net = find("net_assets", &c.net_assets)?;
        let col_weight = find("weight", &c.weight)?;
        let col_size = find("household_size", &c.household_size)?;
        let col_sex = find("householder_sex", &c.householder_sex)?;
        let col_birth = find("householder_birth_year", &c.householder_birth_year)?;
        let col_spouse = c
            .spouse_birth_year
            .as_deref()
            .map(|name| find("spouse_birth_year", name))
            .transpose()?;

        let keys = layout.keys();
        let bands = layout.segments.age_bands.len();
        let year = i32::from(layout.survey_year);
        let mut households = Vec::new();
        for record in reader.records() {
            let record = record.map_err(csv_err)?;
            let line = record.position().map_or(0, |p| p.line());
            let cell = |col: usize| record.get(col).unwrap_or("");
            let bad = |col: usize, problem: &'static str| BuildError::BadCell {
                path: path.to_path_buf(),
                line,
                column: header.get(col).unwrap_or("").to_string(),
                value: cell(col).to_string(),
                problem,
            };
            let net = cell(col_net)
                .parse::<i64>()
                .ok()
                .and_then(|n| n.checked_mul(layout.amount_unit_won))
                .filter(|won| won.abs() <= MAX_AMOUNT)
                .ok_or_else(|| bad(col_net, "is not a whole amount within ±1조 won"))?;
            let weight = parse_weight(cell(col_weight))
                .ok_or_else(|| bad(col_weight, "is not a positive weight"))?;
            let size = cell(col_size)
                .parse::<u32>()
                .map_err(|_| bad(col_size, "is not a household size"))?;
            let birth = cell(col_birth)
                .parse::<u16>()
                .map_err(|_| bad(col_birth, "is not a birth year"))?;
            let segment = match size {
                1 => {
                    let sex = cell(col_sex);
                    let male = if sex == layout.codes.male {
                        1
                    } else if sex == layout.codes.female {
                        0
                    } else {
                        return Err(bad(col_sex, "is neither sex code in the layout"));
                    };
                    layout
                        .band_of(year - i32::from(birth))
                        .map(|band| band * 2 + male)
                }
                2 => {
                    let spouse = match col_spouse {
                        Some(col) if !cell(col).is_empty() => Some(
                            cell(col)
                                .parse::<u16>()
                                .map_err(|_| bad(col, "is not a birth year"))?,
                        ),
                        _ => None,
                    };
                    let older = spouse.map_or(birth, |s| s.min(birth));
                    layout
                        .band_of(year - i32::from(older))
                        .map(|band| 2 * bands + band)
                }
                _ => None,
            };
            households.push(Household {
                net,
                weight,
                segment,
            });
        }
        Ok(Inputs {
            layout,
            published,
            keys,
            households,
        })
    }

    /// Sample households per table segment, in table order.
    pub fn samples(&self) -> Vec<(SegmentKey, usize)> {
        let mut counts = vec![0usize; self.keys.len()];
        for h in &self.households {
            if let Some(s) = h.segment {
                counts[s] += 1;
            }
        }
        self.keys.iter().copied().zip(counts).collect()
    }

    /// Segments with fewer than `MIN_SAMPLE` sample households.
    pub fn thin_segments(&self) -> Vec<(SegmentKey, usize)> {
        self.samples()
            .into_iter()
            .filter(|(_, n)| *n < MIN_SAMPLE)
            .collect()
    }

    pub fn households(&self) -> usize {
        self.households.len()
    }

    /// Households that count toward the aggregates but fall in no table segment.
    pub fn outside_segments(&self) -> usize {
        self.households
            .iter()
            .filter(|h| h.segment.is_none())
            .count()
    }
}

/// Parses a non-negative decimal into millionths, rounding half up past six places.
/// Returns `None` for anything else, and for zero.
fn parse_weight(s: &str) -> Option<u64> {
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !int.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let mut micro: u64 = 0;
    for i in 0..6 {
        micro = micro * 10 + frac.as_bytes().get(i).map_or(0, |b| u64::from(b - b'0'));
    }
    if frac.as_bytes().get(6).is_some_and(|b| *b >= b'5') {
        micro += 1;
    }
    let w = whole.checked_mul(WEIGHT_SCALE)?.checked_add(micro)?;
    (w > 0).then_some(w)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregate {
    MeanNetAssets,
    ShareBelow300m,
    ShareAtOrAbove1b,
}

impl fmt::Display for Aggregate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Aggregate::MeanNetAssets => "mean net assets",
            Aggregate::ShareBelow300m => "share of households below ₩300M",
            Aggregate::ShareAtOrAbove1b => "share of households at or above ₩1B",
        })
    }
}

/// One published figure against the microdata.
#[derive(Debug, Clone)]
pub struct AggregateResult {
    pub aggregate: Aggregate,
    pub passed: bool,
    expected: String,
    actual: String,
}

impl fmt::Display for AggregateResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}: expected {}, actual {}",
            if self.passed { "ok  " } else { "MISS" },
            self.aggregate,
            self.expected,
            self.actual
        )
    }
}

#[derive(Debug, Clone)]
pub struct CheckReport {
    pub results: Vec<AggregateResult>,
    /// The weighted median over every household in the file. Not a table segment.
    pub all_households_median: Won,
}

impl CheckReport {
    pub fn passed(&self) -> bool {
        self.results.iter().all(|r| r.passed)
    }

    fn missed(&self) -> Vec<String> {
        self.results
            .iter()
            .filter(|r| !r.passed)
            .map(|r| r.aggregate.to_string())
            .collect()
    }
}

/// Compares the weighted mean net assets and the two shares with the published figures.
pub fn check(inputs: &Inputs) -> CheckReport {
    let hs = &inputs.households;
    let total: i128 = hs.iter().map(|h| i128::from(h.weight)).sum();
    let weighted = |keep: &dyn Fn(&Household) -> bool| -> i128 {
        hs.iter()
            .filter(|h| keep(h))
            .map(|h| i128::from(h.weight))
            .sum()
    };
    let sum: i128 = hs
        .iter()
        .map(|h| i128::from(h.weight) * i128::from(h.net))
        .sum();
    let below = weighted(&|h| h.net < SHARE_BELOW_WON);
    let above = weighted(&|h| h.net >= SHARE_AT_OR_ABOVE_WON);
    let p = &inputs.published;

    let mean = {
        let expected = i128::from(p.mean_net_assets.value_manwon) * i128::from(MAN);
        let tolerance = i128::from(p.mean_net_assets.tolerance_manwon) * i128::from(MAN);
        AggregateResult {
            aggregate: Aggregate::MeanNetAssets,
            passed: total > 0 && (sum - expected * total).abs() <= tolerance * total,
            expected: format!("{} won ± {}", group(expected), group(tolerance)),
            actual: format!("{} won", group(div_round(sum, total))),
        }
    };
    let share = |aggregate, fig: &ShareFigure, part: i128| AggregateResult {
        aggregate,
        passed: total > 0
            && (BP * part - i128::from(fig.value_bp) * total).abs()
                <= i128::from(fig.tolerance_bp) * total,
        expected: format!(
            "{} ± {} pp",
            percent(i128::from(fig.value_bp), 2),
            hundredths(i128::from(fig.tolerance_bp))
        ),
        actual: percent(div_round(BP * 10 * part, total), 3),
    };
    let mut all: Vec<(i64, u64)> = hs.iter().map(|h| (h.net, h.weight)).collect();
    CheckReport {
        results: vec![
            mean,
            share(Aggregate::ShareBelow300m, &p.share_below_300m, below),
            share(Aggregate::ShareAtOrAbove1b, &p.share_at_or_above_1b, above),
        ],
        all_households_median: Won(weighted_cutoffs(&mut all, &[50])
            .first()
            .copied()
            .unwrap_or(0)),
    }
}

fn div_round(n: i128, d: i128) -> i128 {
    if d == 0 {
        return 0;
    }
    let q = n.div_euclid(d);
    if 2 * n.rem_euclid(d) >= d { q + 1 } else { q }
}

/// `value` in units of 10^-places percent, shown as a percent.
fn percent(value: i128, places: u32) -> String {
    let scale = 10i128.pow(places);
    let sign = if value < 0 { "-" } else { "" };
    let v = value.abs();
    format!(
        "{sign}{}.{:0width$}%",
        v / scale,
        v % scale,
        width = places as usize
    )
}

fn hundredths(value: i128) -> String {
    format!("{}.{:02}", value / 100, value % 100)
}

/// 1234567 as "1,234,567".
pub(crate) fn group(n: i128) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The weighted percentiles named in `at` (ascending, 1 to 99): the k-th is the smallest
/// value whose cumulative weight reaches k% of the total. Sorts `rows` by value.
fn weighted_cutoffs(rows: &mut [(i64, u64)], at: &[u8]) -> Vec<i64> {
    rows.sort_unstable();
    let total: u128 = rows.iter().map(|(_, w)| u128::from(*w)).sum();
    let mut out = Vec::with_capacity(at.len());
    let mut want = at.iter().peekable();
    let mut cum: u128 = 0;
    for (value, weight) in rows.iter() {
        cum += u128::from(*weight);
        while want
            .next_if(|k| 100 * cum >= u128::from(**k) * total)
            .is_some()
        {
            out.push(*value);
        }
    }
    out
}

/// A built table, its JSON exactly as it is written, and the check it passed.
#[derive(Debug)]
pub struct Built {
    pub table: PercentileTable,
    pub json: String,
    pub report: CheckReport,
}

/// Runs `check` and builds the table only when it passes. There is no path to a table
/// that skips the check.
pub fn build(inputs: &Inputs) -> Result<Built, BuildError> {
    let report = check(inputs);
    if !report.passed() {
        return Err(BuildError::CheckFailed(Box::new(report)));
    }
    let all: Vec<u8> = (1..=99).collect();
    let mut per_segment: Vec<Vec<(i64, u64)>> = vec![Vec::new(); inputs.keys.len()];
    for h in &inputs.households {
        if let Some(s) = h.segment {
            per_segment[s].push((h.net, h.weight));
        }
    }
    let mut segments = Vec::with_capacity(inputs.keys.len());
    for (key, mut rows) in inputs.keys.iter().copied().zip(per_segment) {
        if rows.is_empty() {
            return Err(BuildError::EmptySegment(key));
        }
        let cutoffs = weighted_cutoffs(&mut rows, &all);
        segments.push((key, cutoffs.into_iter().map(Won).collect()));
    }
    let l = &inputs.layout;
    let table = PercentileTable::new(
        l.survey_year,
        l.reference_date.clone(),
        l.source.clone(),
        segments,
    )?;
    let json = render(&table);
    Ok(Built {
        table,
        json,
        report,
    })
}

#[derive(Serialize)]
struct SegmentLine<'a> {
    #[serde(flatten)]
    key: SegmentKey,
    cutoffs: &'a [Won],
}

/// The table as JSON with one segment per line, the shape of the committed fixture.
pub fn render(table: &PercentileTable) -> String {
    let s = |v: &str| serde_json::to_string(v).expect("a string serializes");
    let segments: Vec<String> = table
        .segments()
        .map(|(key, cutoffs)| {
            serde_json::to_string(&SegmentLine { key, cutoffs }).expect("a segment serializes")
        })
        .collect();
    let method = if table.method().is_microdata() {
        String::new()
    } else {
        let name = serde_json::to_string(&table.method()).expect("a method serializes");
        format!("  \"method\": {name},\n")
    };
    let attribution = table.attribution().map_or_else(String::new, |a| {
        let a = serde_json::to_string(a).expect("an attribution serializes");
        format!("  \"attribution\": {a},\n")
    });
    format!(
        "{{\n  \"survey_year\": {},\n  \"reference_date\": {},\n  \"source\": {},\n{method}{attribution}  \"segments\": [\n    {}\n  ]\n}}\n",
        table.survey_year(),
        s(table.reference_date()),
        s(table.source()),
        segments.join(",\n    ")
    )
}

/// Writes `contents` to a temporary file beside `path` and renames it over `path`, so a
/// reader never sees a partial table. Creates the parent directory.
pub fn write_atomically(path: &Path, contents: &str) -> Result<(), BuildError> {
    let io_err = |source| BuildError::Io {
        path: path.to_path_buf(),
        source,
    };
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = dir {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    let name = path.file_name().ok_or_else(|| {
        io_err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the output path has no file name",
        ))
    })?;
    let tmp = path.with_file_name(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let result = fs::write(&tmp, contents).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(io_err)
}

/// SplitMix64, as in the engine's `no_inversion` test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// Uniform in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
}

/// Rows per one-percent slot, before scaling: the top half of each segment is sampled more
/// densely, with smaller weights, as a real survey oversamples wealthy households.
fn slot_profile(k: usize) -> usize {
    match k {
        1..=50 => 1,
        51..=90 => 2,
        _ => 4,
    }
}
const PROFILE_SUM: usize = 50 + 80 + 40;
/// The read date the synthetic published figures carry. Fixed, so the fixture regenerates exactly.
const SYNTHETIC_READ_ON: &str = "2026-12-11";

struct SynthRow {
    weight: u64,
    size: u8,
    sex: bool,
    birth: i64,
    spouse: Option<i64>,
    /// In layout units (만원 for the fixture).
    net: i64,
}

/// A synthetic microdata file and the published figures it produces.
pub struct Synthetic {
    pub csv: String,
    /// A `published.toml` holding this file's own aggregates, rounded to the published precision.
    pub published: String,
}

/// Synthetic microdata whose weighted cutoffs are exactly `table`'s, in `layout`'s columns,
/// with `rows` households in total. Each segment gets its own population, split into 100
/// slots of equal weight; slot k ends with a household at exactly cutoff k, and its other
/// households lie strictly between cutoffs k-1 and k. Households outside every segment
/// (larger households, ages outside the bands) fill the file to `rows`.
pub fn synthesize(
    table: &PercentileTable,
    layout: &Layout,
    rows: usize,
    seed: u64,
) -> Result<Synthetic, BuildError> {
    let unit = layout.amount_unit_won;
    let year = i64::from(layout.survey_year);
    let segments: Vec<(SegmentKey, &[Won])> = table.segments().collect();
    if segments.iter().map(|(k, _)| *k).ne(layout.keys()) {
        return Err(BuildError::Synth(
            "the layout's age bands do not give the table's segments".into(),
        ));
    }
    let mut rng = Rng(seed);
    let per_segment = rows * 92 / 100 / segments.len().max(1);
    let mut out: Vec<SynthRow> = Vec::with_capacity(rows);
    for (key, cutoffs) in &segments {
        let units: Vec<i64> = cutoffs
            .iter()
            .map(|c| {
                (c.0 % unit == 0).then_some(c.0 / unit).ok_or_else(|| {
                    BuildError::Synth(format!("{key}: cutoff {} is not a whole unit", c.0))
                })
            })
            .collect::<Result<_, _>>()?;
        // Households in the segment's population, then weight per slot in millionths.
        let slot_mass = (20_000 + rng.below(180_000)) * WEIGHT_SCALE / 100;
        let spread = ((units[98] - units[0]) / 100).max(100);
        for k in 1..=100usize {
            let n = ((slot_profile(k) * per_segment + PROFILE_SUM / 2) / PROFILE_SUM).max(1);
            let shares: Vec<u64> = (0..n).map(|_| 1 + rng.below(9)).collect();
            let share_sum: u64 = shares.iter().sum();
            let mut left = slot_mass;
            for (i, share) in shares.iter().enumerate() {
                let last = i + 1 == n;
                let weight = if last {
                    left
                } else {
                    slot_mass * share / share_sum
                };
                left -= weight;
                let (lo, hi) = match k {
                    1 => (units[0] - spread, units[0] - 1),
                    100 => (units[98] + 1, units[98] + spread.max(units[98] / 2)),
                    _ => (units[k - 2] + 1, units[k - 1] - 1),
                };
                let net = if (last && k < 100) || hi < lo {
                    units[k.min(99) - 1]
                } else {
                    rng.range(lo, hi)
                };
                out.push(person(&mut rng, *key, year, weight, net));
            }
        }
    }
    let Some(fill) = rows.checked_sub(out.len()) else {
        return Err(BuildError::Synth(format!(
            "{rows} rows are too few: the segments alone need {}",
            out.len()
        )));
    };
    for _ in 0..fill {
        out.push(outsider(&mut rng, year, &layout.segments.age_bands));
    }
    for i in (1..out.len()).rev() {
        out.swap(i, rng.below(i as u64 + 1) as usize);
    }

    let c = &layout.columns;
    let spouse_col = c
        .spouse_birth_year
        .as_deref()
        .unwrap_or("spouse_birth_year");
    let mut csv = format!(
        "household_id,{},{},{},{},{},{}\n",
        c.weight,
        c.household_size,
        c.householder_sex,
        c.householder_birth_year,
        spouse_col,
        c.net_assets
    );
    for (id, r) in out.iter().enumerate() {
        let sex = if r.sex {
            &layout.codes.male
        } else {
            &layout.codes.female
        };
        csv.push_str(&format!(
            "{},{}.{:06},{},{},{},{},{}\n",
            id + 1,
            r.weight / WEIGHT_SCALE,
            r.weight % WEIGHT_SCALE,
            r.size,
            sex,
            r.birth,
            r.spouse.map(|s| s.to_string()).unwrap_or_default(),
            r.net
        ));
    }
    Ok(Synthetic {
        published: published_for(&out, unit),
        csv,
    })
}

fn published_for(rows: &[SynthRow], unit: i64) -> String {
    let total: i128 = rows.iter().map(|r| i128::from(r.weight)).sum();
    let won = |r: &SynthRow| i128::from(r.net) * i128::from(unit);
    let sum: i128 = rows.iter().map(|r| i128::from(r.weight) * won(r)).sum();
    let share = |keep: &dyn Fn(i128) -> bool| {
        let part: i128 = rows
            .iter()
            .filter(|r| keep(won(r)))
            .map(|r| i128::from(r.weight))
            .sum();
        div_round(BP * part, total)
    };
    let below = share(&|w| w < i128::from(SHARE_BELOW_WON));
    let above = share(&|w| w >= i128::from(SHARE_AT_OR_ABOVE_WON));
    let mean = div_round(sum, total * i128::from(MAN));
    let figure = |name: &str, field: &str, value: i128| {
        format!(
            "[{name}]\n{field} = {value}\ntolerance_{} = 1\nkosis_table = \"none: synthetic fixture\"\nread_on = \"{}\"\n",
            field.trim_start_matches("value_"),
            SYNTHETIC_READ_ON
        )
    };
    format!(
        "# The figures the synthetic microdata produces, written by `verify table synth`. A real\n# survey's published.toml holds the KOSIS figures instead, each with the KOSIS table id\n# and the date it was read.\n\n{}\n{}\n{}",
        figure("mean_net_assets", "value_manwon", mean),
        figure("share_below_300m", "value_bp", below),
        figure("share_at_or_above_1b", "value_bp", above),
    )
}

fn person(rng: &mut Rng, key: SegmentKey, year: i64, weight: u64, net: i64) -> SynthRow {
    match key {
        SegmentKey::Single {
            sex,
            age_from,
            age_to,
        } => SynthRow {
            weight,
            size: 1,
            sex: sex == Sex::Male,
            birth: year - rng.range(i64::from(age_from), i64::from(age_to)),
            spouse: None,
            net,
        },
        SegmentKey::Couple {
            householder_age_from,
            householder_age_to,
        } => {
            let older = year
                - rng.range(
                    i64::from(householder_age_from),
                    i64::from(householder_age_to),
                );
            let younger = older + rng.range(0, 7);
            // The householder is sometimes the younger partner; the older one still sets the segment.
            let (birth, spouse) = if rng.below(4) == 0 {
                (younger, older)
            } else {
                (older, younger)
            };
            SynthRow {
                weight,
                size: 2,
                sex: rng.below(2) == 0,
                birth,
                spouse: Some(spouse),
                net,
            }
        }
    }
}

fn outsider(rng: &mut Rng, year: i64, bands: &[[u8; 2]]) -> SynthRow {
    let first = bands.iter().map(|b| i64::from(b[0])).min().unwrap_or(20);
    let last = bands.iter().map(|b| i64::from(b[1])).max().unwrap_or(74);
    let (size, age) = match rng.below(4) {
        0 => (1 + rng.below(2) as u8, rng.range(last + 1, last + 15)),
        1 => (1, first - 1),
        _ => (3 + rng.below(3) as u8, rng.range(first + 5, last)),
    };
    let rich = if rng.below(8) == 0 {
        rng.range(0, 400_000)
    } else {
        0
    };
    SynthRow {
        weight: (200 + rng.below(2_800)) * WEIGHT_SCALE + rng.below(WEIGHT_SCALE),
        size,
        sex: rng.below(2) == 0,
        birth: year - age,
        spouse: (size >= 2).then(|| year - age + rng.range(0, 5)),
        net: rng.range(-2_000, 60_000) + rich,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_parse_to_millionths() {
        assert_eq!(parse_weight("1"), Some(1_000_000));
        assert_eq!(parse_weight("1234.5"), Some(1_234_500_000));
        assert_eq!(parse_weight(".25"), Some(250_000));
        assert_eq!(parse_weight("0.0000005"), Some(1));
        assert_eq!(parse_weight("0"), None);
        assert_eq!(parse_weight("-1"), None);
        assert_eq!(parse_weight("1e3"), None);
        assert_eq!(parse_weight(""), None);
        assert_eq!(parse_weight("."), None);
    }

    #[test]
    fn cutoffs_are_the_lower_weighted_quantile() {
        // Four households of equal weight: p25 is the first value, p26 the second.
        let mut rows = vec![(40, 1), (10, 1), (30, 1), (20, 1)];
        assert_eq!(
            weighted_cutoffs(&mut rows, &[25, 26, 50, 75, 99]),
            vec![10, 20, 20, 30, 40]
        );
        // A heavy household moves the median onto itself.
        let mut rows = vec![(10, 1), (20, 5), (30, 1)];
        assert_eq!(weighted_cutoffs(&mut rows, &[1, 50, 99]), vec![10, 20, 30]);
    }

    #[test]
    fn numbers_print_grouped() {
        assert_eq!(group(1_234_567), "1,234,567");
        assert_eq!(group(-1_000), "-1,000");
        assert_eq!(group(12), "12");
        assert_eq!(percent(55_103, 3), "55.103%");
        assert_eq!(percent(5_640, 2), "56.40%");
        assert_eq!(hundredths(5), "0.05");
    }
}
