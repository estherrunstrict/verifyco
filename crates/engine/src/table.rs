use std::fmt;

use serde::{Deserialize, Serialize};

use crate::band::{self, TIER_FLOORS};
use crate::types::{BirthYear, Sex, Tier, Won};

/// Which households a cutoff list describes. Age bands are data, so a table can use
/// 5-year or 10-year bands without a code change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "household", rename_all = "snake_case")]
pub enum SegmentKey {
    Single {
        sex: Sex,
        age_from: u8,
        age_to: u8,
    },
    Couple {
        householder_age_from: u8,
        householder_age_to: u8,
    },
}

impl SegmentKey {
    fn ages(self) -> (u8, u8) {
        match self {
            SegmentKey::Single {
                age_from, age_to, ..
            } => (age_from, age_to),
            SegmentKey::Couple {
                householder_age_from,
                householder_age_to,
            } => (householder_age_from, householder_age_to),
        }
    }

    /// Two keys compete for the same households: same household kind and, for singles, same sex.
    fn same_kind(self, other: SegmentKey) -> bool {
        match (self, other) {
            (SegmentKey::Single { sex: a, .. }, SegmentKey::Single { sex: b, .. }) => a == b,
            (SegmentKey::Couple { .. }, SegmentKey::Couple { .. }) => true,
            _ => false,
        }
    }
}

impl fmt::Display for SegmentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (from, to) = self.ages();
        match self {
            SegmentKey::Single { sex, .. } => {
                write!(f, "single-person households, {sex}, age {from}-{to}")
            }
            SegmentKey::Couple { .. } => {
                write!(f, "two-person households, householder age {from}-{to}")
            }
        }
    }
}

/// How a table's cutoffs were made. The pages word a result by it, so a figure built from
/// published aggregates is never shown as if it came from microdata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Method {
    /// Weighted cutoffs from survey microdata.
    #[default]
    #[serde(rename = "microdata")]
    Microdata,
    /// Cutoffs read off a curve fitted to published aggregates and rescaled per segment.
    /// Each cutoff is an estimate.
    #[serde(rename = "published-scaled")]
    PublishedScaled,
}

impl Method {
    pub fn is_microdata(&self) -> bool {
        *self == Method::Microdata
    }

    /// The private percentile is shown in steps of this many points. A fitted curve is not
    /// precise to one point, so a published-scaled table shows 5-point steps.
    pub(crate) fn private_step(self) -> u8 {
        match self {
            Method::Microdata => 1,
            Method::PublishedScaled => 5,
        }
    }
}

/// The six parts KOSIS asks every use of a published table to name, and the table id the pages
/// link by. Stored results carry it, so it accepts unknown fields: an older build can still read a
/// result that a newer one wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribution {
    pub producer: String,
    pub survey: String,
    /// The date KOSIS shows as 자료갱신일.
    pub compiled_on: String,
    pub read_on: String,
    pub table_title: String,
    /// The KOSIS table id, such as `DT_1HDAAA21`.
    pub table_id: String,
    pub url: String,
}

/// What a result names as its source when its table has an attribution: the attribution with
/// the table's survey year and reference date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    pub survey_year: u16,
    pub reference_date: String,
    pub attribution: Attribution,
}

/// Number of one-percent cutoffs per segment: the 1st to the 99th percentile.
pub const CUTOFFS: usize = 99;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    key: SegmentKey,
    /// `cutoffs[k - 1]` is the weighted k-th percentile of net assets. Exactly 99, non-decreasing.
    cutoffs: Vec<Won>,
}

/// Net-asset cutoffs per household segment from one survey year.
/// Checked when it is built or deserialized, so a value that exists is valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawTable", into = "RawTable")]
pub struct PercentileTable {
    survey_year: u16,
    reference_date: String,
    source: String,
    method: Method,
    attribution: Option<Attribution>,
    segments: Vec<Segment>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    survey_year: u16,
    reference_date: String,
    source: String,
    /// Absent in a microdata table, so tables written before the field existed stay valid.
    #[serde(default, skip_serializing_if = "Method::is_microdata")]
    method: Method,
    /// Absent in a table without a KOSIS attribution, such as a microdata table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribution: Option<Attribution>,
    segments: Vec<RawSegment>,
}

#[derive(Serialize, Deserialize)]
struct RawSegment {
    #[serde(flatten)]
    key: SegmentKey,
    cutoffs: Vec<i64>,
}

impl TryFrom<RawTable> for PercentileTable {
    type Error = TableError;

    fn try_from(raw: RawTable) -> Result<Self, TableError> {
        let segments = raw
            .segments
            .into_iter()
            .map(|s| (s.key, s.cutoffs.into_iter().map(Won).collect()))
            .collect();
        let table = Self::with_method(
            raw.method,
            raw.survey_year,
            raw.reference_date,
            raw.source,
            segments,
        )?;
        match raw.attribution {
            Some(a) => table.with_attribution(a),
            None => Ok(table),
        }
    }
}

impl From<PercentileTable> for RawTable {
    fn from(table: PercentileTable) -> Self {
        RawTable {
            survey_year: table.survey_year,
            reference_date: table.reference_date,
            source: table.source,
            method: table.method,
            attribution: table.attribution,
            segments: table
                .segments
                .into_iter()
                .map(|s| RawSegment {
                    key: s.key,
                    cutoffs: s.cutoffs.into_iter().map(|w| w.0).collect(),
                })
                .collect(),
        }
    }
}

/// The shared report names a couple's tier, so a narrow bounded tier would tell one partner
/// the other's net assets almost exactly. `no_inversion` measures spans against the tier
/// width and cannot catch a narrow tier, so the table refuses one.
fn check_tier_widths(segment: SegmentKey, cutoffs: &[Won]) -> Result<(), TableError> {
    let at = |p: u8| cutoffs[usize::from(p) - 1].0;
    for pair in TIER_FLOORS.windows(2) {
        let ((_, top), (tier, floor)) = (pair[0], pair[1]);
        let width = at(top).saturating_sub(at(floor));
        if width < band::NARROWEST_NET_ASSET_TIER.0 {
            return Err(TableError::NarrowTier {
                segment,
                tier,
                width,
            });
        }
    }
    Ok(())
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    let shape = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    let number = |r: std::ops::Range<usize>| s[r].parse::<u8>().unwrap_or(0);
    shape && (1..=12).contains(&number(5..7)) && (1..=31).contains(&number(8..10))
}

impl PercentileTable {
    /// A microdata table. `segments` holds each key with its 99 cutoffs, in the order the
    /// table keeps them.
    pub fn new(
        survey_year: u16,
        reference_date: String,
        source: String,
        segments: Vec<(SegmentKey, Vec<Won>)>,
    ) -> Result<Self, TableError> {
        Self::with_method(
            Method::Microdata,
            survey_year,
            reference_date,
            source,
            segments,
        )
    }

    /// The only way to make a table; `new` and deserializing call it too. Every method gets
    /// the same checks, the tier-width rule included.
    pub fn with_method(
        method: Method,
        survey_year: u16,
        reference_date: String,
        source: String,
        segments: Vec<(SegmentKey, Vec<Won>)>,
    ) -> Result<Self, TableError> {
        if source.trim().is_empty() {
            return Err(TableError::EmptySource);
        }
        if !is_iso_date(&reference_date) {
            return Err(TableError::BadReferenceDate(reference_date));
        }
        let mut checked: Vec<Segment> = Vec::with_capacity(segments.len());
        for (key, cutoffs) in segments {
            let (from, to) = key.ages();
            if from > to {
                return Err(TableError::BadAgeBand(key));
            }
            if cutoffs.len() != CUTOFFS {
                return Err(TableError::WrongCutoffCount {
                    segment: key,
                    got: cutoffs.len(),
                });
            }
            if let Some(at) = cutoffs.windows(2).position(|w| w[0] > w[1]) {
                return Err(TableError::UnsortedCutoffs {
                    segment: key,
                    percentile: at + 2,
                });
            }
            if let Some(other) = checked.iter().find(|s| {
                let (f, t) = s.key.ages();
                s.key.same_kind(key) && f <= to && from <= t
            }) {
                return Err(TableError::OverlappingSegments(other.key, key));
            }
            if let SegmentKey::Couple { .. } = key {
                check_tier_widths(key, &cutoffs)?;
            }
            checked.push(Segment { key, cutoffs });
        }
        Ok(Self {
            survey_year,
            reference_date,
            source,
            method,
            attribution: None,
            segments: checked,
        })
    }

    /// The table with its KOSIS attribution. Every part must be present, the url https, and the
    /// url's `tblId` the table id, so the short line never links to another table.
    pub fn with_attribution(mut self, a: Attribution) -> Result<Self, TableError> {
        let parts = [
            &a.producer,
            &a.survey,
            &a.compiled_on,
            &a.read_on,
            &a.table_title,
            &a.table_id,
        ];
        let names_table = a.url.split_once('?').is_some_and(|(_, query)| {
            query
                .split('&')
                .any(|kv| kv.strip_prefix("tblId=") == Some(&a.table_id))
        });
        if parts.iter().any(|s| s.trim().is_empty())
            || !a.url.starts_with("https://")
            || !names_table
        {
            return Err(TableError::BadAttribution);
        }
        self.attribution = Some(a);
        Ok(self)
    }

    pub fn survey_year(&self) -> u16 {
        self.survey_year
    }

    pub fn reference_date(&self) -> &str {
        &self.reference_date
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn method(&self) -> Method {
        self.method
    }

    pub fn attribution(&self) -> Option<&Attribution> {
        self.attribution.as_ref()
    }

    /// The source a result names, for a table with an attribution.
    pub fn citation(&self) -> Option<Citation> {
        self.attribution.clone().map(|attribution| Citation {
            survey_year: self.survey_year,
            reference_date: self.reference_date.clone(),
            attribution,
        })
    }

    /// Each segment's key and its 99 cutoffs, in table order.
    pub fn segments(&self) -> impl Iterator<Item = (SegmentKey, &[Won])> + '_ {
        self.segments.iter().map(|s| (s.key, s.cutoffs.as_slice()))
    }

    /// The line every report prints: the source, the survey year, and the reference date.
    /// A published-scaled table is shown in Korean, and its source holds the KOSIS attribution.
    pub fn source_line(&self) -> String {
        match self.method {
            Method::Microdata => format!(
                "{} · {} survey, assets as of {}",
                self.source, self.survey_year, self.reference_date
            ),
            Method::PublishedScaled => format!(
                "{} · {}년 조사, {} 기준 자산",
                self.source, self.survey_year, self.reference_date
            ),
        }
    }

    /// Won bounds `[lo, hi)` of a tier in the couple segment for these two partners.
    /// `None` is an open end: GROWTH has no floor and PREMIER has no ceiling.
    pub fn tier_bounds(
        &self,
        a: BirthYear,
        b: BirthYear,
        tier: Tier,
    ) -> Result<(Option<Won>, Option<Won>), MissingSegment> {
        let (_, cutoffs) = self.couple(a, b)?;
        let at = |p: u8| cutoffs[usize::from(p) - 1];
        let floor = |t: Tier| {
            TIER_FLOORS
                .iter()
                .find(|(tier, _)| *tier == t)
                .map(|(_, p)| at(*p))
        };
        let above = match tier {
            Tier::Growth => Some(Tier::Stable),
            Tier::Stable => Some(Tier::Prime),
            Tier::Prime => Some(Tier::Premier),
            Tier::Premier => None,
        };
        Ok((floor(tier), above.and_then(floor)))
    }

    pub(crate) fn single(
        &self,
        sex: Sex,
        birth: BirthYear,
    ) -> Result<(SegmentKey, &[Won]), MissingSegment> {
        let age = self.age(birth);
        self.find(
            |key| matches!(key, SegmentKey::Single { sex: s, .. } if s == sex),
            age,
        )
        .ok_or(MissingSegment::Single {
            sex,
            age,
            birth_year: birth.get(),
            survey_year: self.survey_year,
        })
    }

    /// The householder is the older partner, so the result does not depend on who is A.
    pub(crate) fn couple(
        &self,
        a: BirthYear,
        b: BirthYear,
    ) -> Result<(SegmentKey, &[Won]), MissingSegment> {
        let householder = a.min(b);
        let age = self.age(householder);
        self.find(|key| matches!(key, SegmentKey::Couple { .. }), age)
            .ok_or(MissingSegment::Couple {
                householder_age: age,
                householder_birth_year: householder.get(),
                survey_year: self.survey_year,
            })
    }

    /// Age in the survey year (연 나이). The input has no birth month.
    fn age(&self, birth: BirthYear) -> i32 {
        i32::from(self.survey_year) - i32::from(birth.get())
    }

    fn find(&self, kind: impl Fn(SegmentKey) -> bool, age: i32) -> Option<(SegmentKey, &[Won])> {
        self.segments
            .iter()
            .find(|s| {
                let (from, to) = s.key.ages();
                kind(s.key) && (i32::from(from)..=i32::from(to)).contains(&age)
            })
            .map(|s| (s.key, s.cutoffs.as_slice()))
    }
}

/// How many cutoffs the value reaches, 0 to 99. A value equal to a cutoff reaches it,
/// so a tier changes exactly at the cutoff.
pub(crate) fn percentile_of(cutoffs: &[Won], value: Won) -> u8 {
    let reached = cutoffs.partition_point(|c| *c <= value);
    u8::try_from(reached).expect("a table segment holds 99 cutoffs")
}

pub(crate) fn tier_in(cutoffs: &[Won], value: Won) -> Tier {
    band::tier_of(percentile_of(cutoffs, value))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableError {
    EmptySource,
    /// The attribution lacks a part, its url is not https, or the url names another table.
    BadAttribution,
    BadReferenceDate(String),
    BadAgeBand(SegmentKey),
    WrongCutoffCount {
        segment: SegmentKey,
        got: usize,
    },
    UnsortedCutoffs {
        segment: SegmentKey,
        percentile: usize,
    },
    OverlappingSegments(SegmentKey, SegmentKey),
    /// A bounded tier of a couple segment is narrower than the narrowest report band.
    NarrowTier {
        segment: SegmentKey,
        tier: Tier,
        width: i64,
    },
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TableError::EmptySource => f.write_str("the table has no source line"),
            TableError::BadAttribution => f.write_str(
                "the attribution needs every part and an https url that names its table id",
            ),
            TableError::BadReferenceDate(d) => {
                write!(f, "reference_date {d:?} is not YYYY-MM-DD")
            }
            TableError::BadAgeBand(s) => write!(f, "{s}: age_from is above age_to"),
            TableError::WrongCutoffCount { segment, got } => {
                write!(f, "{segment}: {got} cutoffs, expected {CUTOFFS}")
            }
            TableError::UnsortedCutoffs {
                segment,
                percentile,
            } => write!(
                f,
                "{segment}: cutoff {percentile} is below cutoff {}",
                percentile - 1
            ),
            TableError::OverlappingSegments(a, b) => write!(f, "{a} overlaps {b}"),
            TableError::NarrowTier {
                segment,
                tier,
                width,
            } => write!(
                f,
                "{segment}: the {tier:?} tier is {width} won wide, under the minimum {}",
                band::NARROWEST_NET_ASSET_TIER.0
            ),
        }
    }
}

impl std::error::Error for TableError {}

/// No table segment covers this person or couple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingSegment {
    Single {
        sex: Sex,
        age: i32,
        birth_year: u16,
        survey_year: u16,
    },
    Couple {
        householder_age: i32,
        householder_birth_year: u16,
        survey_year: u16,
    },
}

impl fmt::Display for MissingSegment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MissingSegment::Single {
                sex,
                age,
                birth_year,
                survey_year,
            } => write!(
                f,
                "missing segment: single-person households, {sex}, age {age} (born {birth_year}) is not in the {survey_year} table"
            ),
            MissingSegment::Couple {
                householder_age,
                householder_birth_year,
                survey_year,
            } => write!(
                f,
                "missing segment: two-person households, householder age {householder_age} (born {householder_birth_year}) is not in the {survey_year} table"
            ),
        }
    }
}

impl std::error::Error for MissingSegment {}
