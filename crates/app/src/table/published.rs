//! Builds a `PercentileTable` from published KOSIS figures instead of microdata.
//!
//! The national curve `Q(p)` runs through the published decile boundaries and bracket shares as
//! a monotone cubic (PCHIP), with a Pareto tail above P90 fitted to the top-decile mean. A
//! straight line between knots would spread each bracket's households evenly, which puts the
//! -1억 to 0 bracket's average at -5,000만원 and the lowest quintile's mean 7.8% under its
//! published value; the cubic keeps every knot and lets the density change smoothly instead.
//! Each segment's curve is `a + b * Q(p)`, with `a` and `b` chosen so that the segment's
//! published median and mean hold exactly on the curve. The fit uses `f64`; the
//! table gets whole-만원 cutoffs, so a last-bit difference in `powf` between platforms changes
//! a byte only if a cutoff sits within that difference of a half 만원. `table_published` rebuilds
//! the committed table on every CI run to catch that.
//!
//! Nothing is written unless the curve reproduces the published mean and quintile means
//! within the tolerances in the input file.

use std::fmt;
use std::path::Path;

use engine::{Method, NARROWEST_NET_ASSET_TIER, PercentileTable, SegmentKey, Sex, TableError, Won};
use serde::Deserialize;
use thiserror::Error;

use crate::table::build::{BuildError, group, render};

const MAN: i64 = 10_000;
/// The share of households above P90.
const TOP: f64 = 0.1;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    survey_year: u16,
    reference_date: String,
    attribution: Attribution,
    tolerance: Tolerance,
    deciles: Deciles,
    mean: Figure,
    quintile_means: QuintileMeans,
    top_decile: TopDecile,
    brackets: Brackets,
    segments: Vec<SegmentFigures>,
}

/// The six parts KOSIS asks every use to name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Attribution {
    producer: String,
    survey: String,
    compiled_on: String,
    read_on: String,
    table_title: String,
    url: String,
}

impl Attribution {
    /// The KOSIS table id, the `tblId` parameter of the url.
    fn table_id(&self) -> Option<&str> {
        let (_, query) = self.url.split_once('?')?;
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix("tblId="))
            .filter(|id| !id.is_empty())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tolerance {
    mean_manwon: i64,
    /// Relative to each published quintile mean, in tenths of a percent.
    quintile_mean_permille: i64,
    top_decile_share_permille: i64,
}

/// Where a figure was read, so the yearly update can read it again.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    source: String,
    url: String,
    read_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deciles {
    boundaries_manwon: Vec<i64>,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Figure {
    value_manwon: i64,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuintileMeans {
    values_manwon: Vec<i64>,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TopDecile {
    mean_manwon: i64,
    share_permille: i64,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Brackets {
    /// The edges between brackets, ascending. One fewer than the shares.
    edges_manwon: Vec<i64>,
    /// Household shares per bracket in tenths of a percent, lowest bracket first.
    shares_permille: Vec<i64>,
    /// Not published: where the open lowest bracket is assumed to start. Equal to the lowest
    /// edge, it puts that bracket's households all at the edge.
    floor_manwon: i64,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Household {
    /// Single-person households: one segment per sex, both on the same curve.
    Single,
    /// All households by householder age. The engine's couple segments use these.
    HouseholderAge,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SegmentFigures {
    household: Household,
    label: String,
    age_from: u8,
    age_to: u8,
    mean_manwon: i64,
    median_manwon: i64,
    #[serde(flatten)]
    from: Source,
}

#[derive(Debug, Error)]
pub enum PublishedError {
    #[error(transparent)]
    Read(#[from] BuildError),
    #[error("{0}")]
    Invalid(String),
    #[error("the curve misses the published figures; no table written")]
    CheckFailed(Box<CurveReport>),
    #[error("segment {label}: {message}")]
    Segment { label: String, message: String },
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

impl Source {
    fn check(&self, name: &str) -> Result<(), String> {
        if self.source.trim().is_empty() || !self.url.starts_with("https://") {
            return Err(format!("{name}: source is empty or url is not https"));
        }
        if !is_date(&self.read_on) {
            return Err(format!(
                "{name}: read_on {:?} is not YYYY-MM-DD",
                self.read_on
            ));
        }
        Ok(())
    }
}

impl Published {
    pub fn parse(text: &str) -> Result<Self, String> {
        let p: Published = toml::from_str(text).map_err(|e| e.to_string())?;
        let a = &p.attribution;
        if [&a.producer, &a.survey, &a.table_title]
            .iter()
            .any(|s| s.trim().is_empty())
            || !is_date(&a.compiled_on)
            || !is_date(&a.read_on)
            || !a.url.starts_with("https://")
        {
            return Err("attribution needs producer, survey, compiled_on, read_on, table_title, and an https url".into());
        }
        if a.table_id().is_none() {
            return Err("attribution url names no KOSIS table: it needs a tblId parameter".into());
        }
        for (name, from) in [
            ("deciles", &p.deciles.from),
            ("mean", &p.mean.from),
            ("quintile_means", &p.quintile_means.from),
            ("top_decile", &p.top_decile.from),
            ("brackets", &p.brackets.from),
        ] {
            from.check(name)?;
        }
        for s in &p.segments {
            s.from.check(&format!("segment {}", s.label))?;
        }
        if p.deciles.boundaries_manwon.len() != 9 {
            return Err("deciles.boundaries_manwon needs P10 to P90, 9 values".into());
        }
        if p.quintile_means.values_manwon.len() != 5 {
            return Err("quintile_means.values_manwon needs 5 values".into());
        }
        let b = &p.brackets;
        if b.shares_permille.len() != b.edges_manwon.len() + 1 || b.edges_manwon.is_empty() {
            return Err("brackets needs one more share than edges".into());
        }
        let total: i64 = b.shares_permille.iter().sum();
        if b.shares_permille.iter().any(|s| *s < 0) || (total - 1000).abs() > 3 {
            return Err(format!(
                "brackets.shares_permille sum to {total}, not 1000 within rounding"
            ));
        }
        // A tolerance wide enough to pass any curve would make the check meaningless, so each is
        // capped: 5% of the published mean, 5% of each quintile mean, 1 percentage point for the
        // share.
        let t = &p.tolerance;
        let cap = p.mean.value_manwon.abs() / 20;
        if !(0..=cap).contains(&t.mean_manwon)
            || !(0..=50).contains(&t.quintile_mean_permille)
            || !(0..=10).contains(&t.top_decile_share_permille)
        {
            return Err(format!(
                "tolerances must be 0 to {cap} 만원 (5% of the mean), 0 to 50 permille of each quintile mean, and 0 to 10 permille for the share"
            ));
        }
        check_bands(&p.segments)?;
        if !p.segments.iter().any(|s| s.household == Household::Single)
            || !p
                .segments
                .iter()
                .any(|s| s.household == Household::HouseholderAge)
        {
            return Err(
                "segments need a single entry and at least one householder_age entry".into(),
            );
        }
        Ok(p)
    }

    /// The attribution as the table carries it, with the KOSIS table id from the url.
    fn table_attribution(&self) -> engine::Attribution {
        let a = &self.attribution;
        engine::Attribution {
            producer: a.producer.clone(),
            survey: a.survey.clone(),
            compiled_on: a.compiled_on.clone(),
            read_on: a.read_on.clone(),
            table_title: a.table_title.clone(),
            table_id: a.table_id().unwrap_or_default().to_owned(),
            url: a.url.clone(),
        }
    }

    /// The six-part attribution, in Korean, as the source line starts.
    fn attribution_line(&self) -> String {
        let a = &self.attribution;
        format!(
            "{}, 「{}」, 자료갱신일 {}, 조회일 {}, 「{}」, {}",
            a.producer, a.survey, a.compiled_on, a.read_on, a.table_title, a.url
        )
    }
}

/// The householder age bands must run without a gap, or a couple whose older partner falls in
/// the gap gets no report. The single-person band must cover the same ages.
fn check_bands(segments: &[SegmentFigures]) -> Result<(), String> {
    let mut bands: Vec<(u8, u8)> = segments
        .iter()
        .filter(|s| s.household == Household::HouseholderAge)
        .map(|s| (s.age_from, s.age_to))
        .collect();
    bands.sort_unstable();
    for w in bands.windows(2) {
        if u16::from(w[1].0) != u16::from(w[0].1) + 1 {
            return Err(format!(
                "householder age bands {}-{} and {}-{} leave a gap or overlap",
                w[0].0, w[0].1, w[1].0, w[1].1
            ));
        }
    }
    let (from, to) = (bands[0].0, bands[bands.len() - 1].1);
    for s in segments.iter().filter(|s| s.household == Household::Single) {
        if s.age_from > from || s.age_to < to {
            return Err(format!(
                "segment {}: ages {}-{} do not cover the householder bands {from}-{to}",
                s.label, s.age_from, s.age_to
            ));
        }
    }
    Ok(())
}

/// The national quantile function: a monotone cubic through the knots up to P90, Pareto above.
#[derive(Debug, Clone)]
pub struct Curve {
    /// `(value in 만원, cumulative share)`, strictly increasing in both, ending at P90. The first
    /// knot's share is above zero when the lowest bracket sits at one value.
    knots: Vec<(f64, f64)>,
    /// `dQ/dp` at each knot.
    slopes: Vec<f64>,
    p90: f64,
    alpha: f64,
}

/// PCHIP slopes (Fritsch and Butland, as in SciPy's `PchipInterpolator`): a weighted harmonic
/// mean of the neighbouring secants inside, a one-sided three-point estimate at each end. With
/// every secant positive, each slope lies between 0 and 3 times its secants, so the cubic
/// between two knots never turns back.
fn pchip_slopes(knots: &[(f64, f64)]) -> Vec<f64> {
    let h: Vec<f64> = knots.windows(2).map(|w| w[1].1 - w[0].1).collect();
    let d: Vec<f64> = knots
        .windows(2)
        .zip(&h)
        .map(|(w, h)| (w[1].0 - w[0].0) / h)
        .collect();
    let n = knots.len();
    if n == 2 {
        return vec![d[0], d[0]];
    }
    let end = |h0: f64, h1: f64, d0: f64, d1: f64| {
        let m = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        m.max(0.0)
    };
    let mut m = vec![0.0; n];
    m[0] = end(h[0], h[1], d[0], d[1]);
    for k in 1..n - 1 {
        let (w1, w2) = (2.0 * h[k] + h[k - 1], h[k] + 2.0 * h[k - 1]);
        m[k] = (w1 + w2) / (w1 / d[k - 1] + w2 / d[k]);
    }
    m[n - 1] = end(h[n - 2], h[n - 3], d[n - 2], d[n - 3]);
    m
}

impl Curve {
    fn fit(p: &Published) -> Result<Self, String> {
        let d = &p.deciles.boundaries_manwon;
        let p90 = d[8] as f64;
        let b = &p.brackets;
        let mut knots: Vec<(f64, f64)> = vec![(b.floor_manwon as f64, 0.0)];
        let mut cumulative = 0;
        for (edge, share) in b.edges_manwon.iter().zip(&b.shares_permille) {
            cumulative += share;
            if *edge as f64 >= p90 {
                return Err(format!(
                    "bracket edge {edge} is at or above P90 {}; the tail covers that range",
                    d[8]
                ));
            }
            knots.push((*edge as f64, cumulative as f64 / 1000.0));
        }
        for (k, boundary) in d.iter().enumerate() {
            knots.push((*boundary as f64, (k + 1) as f64 / 10.0));
        }
        knots.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)));
        knots.dedup();
        // A floor equal to the lowest edge puts the lowest bracket at that one value: the curve
        // starts there at the bracket's share.
        if b.floor_manwon == b.edges_manwon[0] && knots.len() > 1 && knots[1].0 == knots[0].0 {
            knots.remove(0);
        }
        for w in knots.windows(2) {
            let ((x1, f1), (x2, f2)) = (w[0], w[1]);
            if !(x2 > x1 && f2 > f1) {
                return Err(format!(
                    "knot out of order: {} 만원 at {:.1}% and {} 만원 at {:.1}%",
                    x1,
                    f1 * 100.0,
                    x2,
                    f2 * 100.0
                ));
            }
        }
        let top_mean = p.top_decile.mean_manwon as f64;
        if top_mean <= p90 {
            return Err(format!(
                "top_decile.mean_manwon {} is not above P90 {}",
                p.top_decile.mean_manwon, d[8]
            ));
        }
        // A Pareto tail from P90 has mean alpha / (alpha - 1) * P90.
        let alpha = top_mean / (top_mean - p90);
        let slopes = pchip_slopes(&knots);
        Ok(Self {
            knots,
            slopes,
            p90,
            alpha,
        })
    }

    /// The knot interval `i` as `(p0, x0, m0, p1, x1, m1)`.
    fn piece(&self, i: usize) -> (f64, f64, f64, f64, f64, f64) {
        let ((x0, p0), (x1, p1)) = (self.knots[i], self.knots[i + 1]);
        (p0, x0, self.slopes[i], p1, x1, self.slopes[i + 1])
    }

    /// The value at cumulative share `p`, 0 < p < 1, in 만원.
    pub fn quantile(&self, p: f64) -> f64 {
        if p >= 1.0 - TOP {
            return self.p90 * (TOP / (1.0 - p)).powf(1.0 / self.alpha);
        }
        if p <= self.knots[0].1 {
            return self.knots[0].0;
        }
        let i = self.knots.partition_point(|(_, f)| *f < p).max(1) - 1;
        let (p0, x0, m0, p1, x1, m1) = self.piece(i);
        let h = p1 - p0;
        let t = (p - p0) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * x0
            + (t3 - 2.0 * t2 + t) * h * m0
            + (-2.0 * t3 + 3.0 * t2) * x1
            + (t3 - t2) * h * m1
    }

    /// The integral of the quantile function from `p1` to `p2`: the mean of the households
    /// between those shares, times their share.
    fn integral(&self, p1: f64, p2: f64) -> f64 {
        let linear_top = 1.0 - TOP;
        let (floor, mass) = self.knots[0];
        let mut sum = (p2.min(mass) - p1).max(0.0) * floor;
        for i in 0..self.knots.len() - 1 {
            let (p0, x0, m0, p1_, x1, m1) = self.piece(i);
            let h = p1_ - p0;
            // Antiderivative in t of the cubic Hermite piece, times h.
            let at = |p: f64| {
                let t = (p - p0) / h;
                let (t2, t3, t4) = (t * t, t * t * t, t * t * t * t);
                h * ((t4 / 2.0 - t3 + t) * x0
                    + (t4 / 4.0 - 2.0 * t3 / 3.0 + t2 / 2.0) * h * m0
                    + (-t4 / 2.0 + t3) * x1
                    + (t4 / 4.0 - t3 / 3.0) * h * m1)
            };
            let (lo, hi) = (p1.max(p0), p2.min(p1_).min(linear_top));
            if hi > lo {
                sum += at(hi) - at(lo);
            }
        }
        if p2 > linear_top {
            // Antiderivative of P90 * (0.1 / (1 - p))^(1/alpha), zero at p = 1.
            let k = 1.0 - 1.0 / self.alpha;
            let at = |p: f64| -self.p90 * TOP.powf(1.0 / self.alpha) * (1.0 - p).powf(k) / k;
            sum += at(p2) - at(p1.max(linear_top));
        }
        sum
    }

    fn mean_between(&self, p1: f64, p2: f64) -> f64 {
        self.integral(p1, p2) / (p2 - p1)
    }
}

/// One published figure beside the curve's value.
#[derive(Debug, Clone)]
pub struct Comparison {
    pub name: String,
    pub published: f64,
    pub curve: f64,
    pub tolerance: f64,
    pub unit: &'static str,
    /// The tolerance as tenths of a percent of the published value, when it is relative.
    pub relative_permille: Option<i64>,
}

impl Comparison {
    pub fn passed(&self) -> bool {
        (self.curve - self.published).abs() <= self.tolerance
    }
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (curve, published, tolerance) = if self.unit == "%" {
            (
                format!("{:.2}", self.curve),
                format!("{:.1}", self.published),
                format!("{:.2}", self.tolerance),
            )
        } else {
            let g = |x: f64| group(x.round() as i128);
            (g(self.curve), g(self.published), g(self.tolerance))
        };
        let relative = self
            .relative_permille
            .map(|r| format!(" ({:.1}%)", r as f64 / 10.0))
            .unwrap_or_default();
        write!(
            f,
            "{}: curve {curve} {u}, published {published} {u}, tolerance {tolerance} {u}{relative}: {}",
            self.name,
            if self.passed() { "ok" } else { "MISSED" },
            u = self.unit,
        )
    }
}

/// A segment's line, `a + b * Q(p)`.
#[derive(Debug, Clone)]
pub struct SegmentFit {
    pub label: String,
    pub a: f64,
    pub b: f64,
    pub median_manwon: f64,
    pub mean_manwon: f64,
}

#[derive(Debug, Clone)]
pub struct CurveReport {
    pub comparisons: Vec<Comparison>,
    pub alpha: f64,
    pub p95: f64,
    pub p99: f64,
    pub segments: Vec<SegmentFit>,
}

impl CurveReport {
    pub fn passed(&self) -> bool {
        self.comparisons.iter().all(Comparison::passed)
    }
}

impl fmt::Display for CurveReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{}",
            if self.passed() {
                "check passed"
            } else {
                "check FAILED"
            }
        )?;
        for c in &self.comparisons {
            writeln!(f, "  {c}")?;
        }
        writeln!(
            f,
            "tail above P90: alpha {:.4}, P95 {} 만원, P99 {} 만원",
            self.alpha,
            group(self.p95.round() as i128),
            group(self.p99.round() as i128)
        )?;
        for s in &self.segments {
            writeln!(
                f,
                "segment {}: a {:.1} 만원, b {:.4}; median {} and mean {} 만원 hold on the curve",
                s.label,
                s.a,
                s.b,
                group(s.median_manwon.round() as i128),
                group(s.mean_manwon.round() as i128)
            )?;
        }
        Ok(())
    }
}

pub struct Built {
    pub table: PercentileTable,
    pub json: String,
    pub report: CurveReport,
}

/// Fits the curve, checks it, and builds the table. There is no path to a table that skips
/// the check.
pub fn build(p: &Published) -> Result<Built, PublishedError> {
    let curve = Curve::fit(p).map_err(PublishedError::Invalid)?;
    let curve_mean = curve.mean_between(0.0, 1.0);
    let median = curve.quantile(0.5);
    let tol = &p.tolerance;
    let mut comparisons = vec![Comparison {
        name: "mean".into(),
        published: p.mean.value_manwon as f64,
        curve: curve_mean,
        tolerance: tol.mean_manwon as f64,
        unit: "만원",
        relative_permille: None,
    }];
    for (q, published) in p.quintile_means.values_manwon.iter().enumerate() {
        let from = q as f64 / 5.0;
        comparisons.push(Comparison {
            name: format!("quintile {} mean", q + 1),
            published: *published as f64,
            curve: curve.mean_between(from, from + 0.2),
            tolerance: (*published as f64).abs() * tol.quintile_mean_permille as f64 / 1000.0,
            unit: "만원",
            relative_permille: Some(tol.quintile_mean_permille),
        });
    }
    // The tail is fitted to the top decile's mean, so its share of the curve's total follows.
    comparisons.push(Comparison {
        name: "top-decile share".into(),
        published: p.top_decile.share_permille as f64 / 10.0,
        curve: 100.0 * curve.mean_between(1.0 - TOP, 1.0) * TOP / curve_mean,
        tolerance: tol.top_decile_share_permille as f64 / 10.0,
        unit: "%",
        relative_permille: None,
    });

    let mut fits = Vec::new();
    let mut segments = Vec::new();
    let mut labels: Vec<(SegmentKey, &str)> = Vec::new();
    for s in &p.segments {
        let err = |message: String| PublishedError::Segment {
            label: s.label.clone(),
            message,
        };
        let (mean_s, median_s) = (s.mean_manwon as f64, s.median_manwon as f64);
        let b = (mean_s - median_s) / (curve_mean - median);
        if !(b.is_finite() && b > 0.0) {
            return Err(err(format!(
                "the mean {} and median {} give a scale of {b:.4}; it must be positive",
                s.mean_manwon, s.median_manwon
            )));
        }
        let a = median_s - b * median;
        let cutoffs: Vec<Won> = (1..=99)
            .map(|k| {
                let manwon = (a + b * curve.quantile(f64::from(k) / 100.0)).round();
                // `as` saturates, so a value past i64 shows up here as an overflow, not a wrap.
                (manwon as i64)
                    .checked_mul(MAN)
                    .filter(|won| won.abs() <= engine::MAX_AMOUNT)
                    .map(Won)
                    .ok_or_else(|| err(format!("cutoff {k} is {manwon} 만원, past ₩1조")))
            })
            .collect::<Result<_, _>>()?;
        if s.age_from > s.age_to {
            return Err(err("age_from is above age_to".into()));
        }
        match s.household {
            Household::Single => {
                for sex in [Sex::Female, Sex::Male] {
                    let key = SegmentKey::Single {
                        sex,
                        age_from: s.age_from,
                        age_to: s.age_to,
                    };
                    labels.push((key, &s.label));
                    segments.push((key, cutoffs.clone()));
                }
            }
            Household::HouseholderAge => {
                let key = SegmentKey::Couple {
                    householder_age_from: s.age_from,
                    householder_age_to: s.age_to,
                };
                labels.push((key, &s.label));
                segments.push((key, cutoffs));
            }
        }
        fits.push(SegmentFit {
            label: s.label.clone(),
            a,
            b,
            median_manwon: a + b * median,
            mean_manwon: a + b * curve_mean,
        });
    }

    let report = CurveReport {
        comparisons,
        alpha: curve.alpha,
        p95: curve.quantile(0.95),
        p99: curve.quantile(0.99),
        segments: fits,
    };
    if !report.passed() {
        return Err(PublishedError::CheckFailed(Box::new(report)));
    }
    let table = PercentileTable::with_method(
        Method::PublishedScaled,
        p.survey_year,
        p.reference_date.clone(),
        p.attribution_line(),
        segments,
    )
    .and_then(|t| t.with_attribution(p.table_attribution()))
    .map_err(|e| match e {
        // Name the segment as the input file does: these are all households by householder
        // age, not the two-person households the engine's key describes.
        TableError::NarrowTier {
            segment,
            tier,
            width,
        } => PublishedError::Segment {
            label: labels
                .iter()
                .find(|(key, _)| *key == segment)
                .map_or_else(|| segment.to_string(), |(_, label)| (*label).to_owned()),
            message: format!(
                "the {tier:?} tier is {width} won wide, under the minimum {}",
                NARROWEST_NET_ASSET_TIER.0
            ),
        },
        other => PublishedError::Invalid(other.to_string()),
    })?;
    let json = render(&table);
    Ok(Built {
        table,
        json,
        report,
    })
}

/// Reads and parses the input file.
pub fn read(path: &Path) -> Result<Published, PublishedError> {
    let text = std::fs::read_to_string(path).map_err(|source| BuildError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Published::parse(&text).map_err(|message| {
        BuildError::Config {
            path: path.to_path_buf(),
            message,
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIGURES: &str = include_str!("../../../../tables/published/2026.toml");

    fn curve() -> (Published, Curve) {
        let p = Published::parse(FIGURES).unwrap();
        let c = Curve::fit(&p).unwrap();
        (p, c)
    }

    /// The cubic passes through every published decile boundary and every bracket edge at its
    /// cumulative share, so the deciles, the median and the bracket shares hold exactly.
    #[test]
    fn the_curve_holds_every_decile_and_bracket_share() {
        let (p, c) = curve();
        for (k, boundary) in p.deciles.boundaries_manwon.iter().enumerate() {
            let at = c.quantile((k + 1) as f64 / 10.0);
            assert!((at - *boundary as f64).abs() < 1e-6, "P{}0: {at}", k + 1);
        }
        let mut cumulative = 0;
        for (edge, share) in p
            .brackets
            .edges_manwon
            .iter()
            .zip(&p.brackets.shares_permille)
        {
            cumulative += share;
            let at = c.quantile(cumulative as f64 / 1000.0);
            assert!((at - *edge as f64).abs() < 1e-6, "edge {edge}: {at}");
        }
    }

    /// With the floor at the lowest edge, the 0.1% below -1억 sit at -1억, and the curve never
    /// turns back.
    #[test]
    fn the_curve_starts_at_the_floor_and_rises() {
        let (p, c) = curve();
        let floor = p.brackets.floor_manwon as f64;
        assert_eq!(c.quantile(0.0005), floor);
        assert_eq!(c.quantile(0.001), floor);
        let mut last = floor;
        for i in 1..100_000 {
            let q = c.quantile(f64::from(i) / 100_000.0);
            assert!(q >= last, "Q falls at {i}: {last} to {q}");
            last = q;
        }
    }

    /// The closed-form integral agrees with a plain sum over the quantile function.
    #[test]
    fn the_integral_matches_a_numeric_sum() {
        let (_, c) = curve();
        let n = 200_000;
        let numeric: f64 = (0..n)
            .map(|i| c.quantile((f64::from(i) + 0.5) / f64::from(n) * 0.9))
            .sum::<f64>()
            * 0.9
            / f64::from(n);
        let exact = c.integral(0.0, 0.9);
        assert!(
            (numeric - exact).abs() < 1e-7 * exact.abs(),
            "{numeric} vs {exact}"
        );
        let q1 = c.mean_between(0.0, 0.2);
        let part = c.mean_between(0.0, 0.05) * 0.25 + c.mean_between(0.05, 0.2) * 0.75;
        assert!((q1 - part).abs() < 1e-9, "{q1} vs {part}");
    }

    /// A floor above the lowest edge is a knot out of order.
    #[test]
    fn a_floor_above_the_lowest_edge_is_refused() {
        let text = FIGURES.replacen("floor_manwon = -10000", "floor_manwon = -5000", 1);
        let err = Curve::fit(&Published::parse(&text).unwrap()).unwrap_err();
        assert!(err.contains("knot out of order"), "{err}");
    }
}
