use std::fmt;

use serde::{Deserialize, Serialize};

use crate::band::{MoneyBand, PercentBand};
use crate::clean::{Arrears, CheckKind, CleanPass};
use crate::table::{Citation, Method, SegmentKey};
use crate::years::ThreeYear;

/// An amount in won. Money is never a float.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Won(pub i64);

/// The largest amount accepted for any input (1조 won). Sums of two inputs stay far inside `i64`.
pub const MAX_AMOUNT: i64 = 1_000_000_000_000;

/// Net assets. Negative values (more debt than assets) are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct NetAssets(i64);

impl NetAssets {
    pub fn new(won: i64) -> Result<Self, InputError> {
        check("net_assets", won, -MAX_AMOUNT, MAX_AMOUNT).map(Self)
    }

    pub fn won(self) -> Won {
        Won(self.0)
    }
}

/// A monthly flow such as take-home pay or spending. Never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct MonthlyWon(i64);

impl MonthlyWon {
    pub fn new(won: i64) -> Result<Self, InputError> {
        check("monthly amount", won, 0, MAX_AMOUNT).map(Self)
    }

    pub fn won(self) -> Won {
        Won(self.0)
    }
}

/// A birth year. Whether a table segment covers it is the table's question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct BirthYear(u16);

impl BirthYear {
    pub fn new(year: i64) -> Result<Self, InputError> {
        check("birth_year", year, 1900, 2100).map(|y| Self(y as u16))
    }

    pub fn get(self) -> u16 {
        self.0
    }
}

fn check(field: &'static str, value: i64, min: i64, max: i64) -> Result<i64, InputError> {
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(InputError::OutOfRange {
            field,
            value,
            min,
            max,
        })
    }
}

macro_rules! i64_conversions {
    ($t:ty) => {
        impl TryFrom<i64> for $t {
            type Error = InputError;
            fn try_from(value: i64) -> Result<Self, InputError> {
                Self::new(value)
            }
        }
        impl From<$t> for i64 {
            fn from(value: $t) -> i64 {
                i64::from(value.0)
            }
        }
    };
}
i64_conversions!(NetAssets);
i64_conversions!(MonthlyWon);
i64_conversions!(BirthYear);

/// A yearly amount, such as one 귀속 year's take-home pay. Never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(into = "i64")]
pub struct AnnualWon(i64);

impl AnnualWon {
    /// `field` names the input in the error, such as `take_home_annual`.
    pub fn new(field: &'static str, won: i64) -> Result<Self, InputError> {
        check(field, won, 0, MAX_AMOUNT).map(Self)
    }

    pub fn won(self) -> Won {
        Won(self.0)
    }
}

impl From<AnnualWon> for i64 {
    fn from(value: AnnualWon) -> i64 {
        value.0
    }
}

/// One 귀속 year of one partner: what the partner took home and spent by card and cash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct YearFigures {
    year: u16,
    take_home_annual: AnnualWon,
    /// Card and cash spending together.
    spending_annual: AnnualWon,
}

impl YearFigures {
    pub fn new(year: i64, take_home_annual: i64, spending_annual: i64) -> Result<Self, InputError> {
        Ok(Self {
            year: check("year", year, 1900, 2100)? as u16,
            take_home_annual: AnnualWon::new("take_home_annual", take_home_annual)?,
            spending_annual: AnnualWon::new("spending_annual", spending_annual)?,
        })
    }

    pub fn year(&self) -> u16 {
        self.year
    }

    pub fn take_home_annual(&self) -> AnnualWon {
        self.take_home_annual
    }

    pub fn spending_annual(&self) -> AnnualWon {
        self.spending_annual
    }
}

/// The most years a partner brings, and the widest span of calendar years a couple may cover.
pub const MAX_YEARS: usize = 3;

/// One to three `YearFigures` in increasing year order, no year twice, inside `MAX_YEARS`
/// consecutive years. A value that exists holds all of that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(into = "Vec<YearFigures>")]
pub struct Years(Vec<YearFigures>);

impl Years {
    /// Sorts by year and refuses zero years, more than `MAX_YEARS`, a repeated year, and years
    /// further apart than `MAX_YEARS` consecutive years.
    pub fn new(mut years: Vec<YearFigures>) -> Result<Self, InputError> {
        if years.is_empty() {
            return Err(InputError::NoYears);
        }
        if years.len() > MAX_YEARS {
            return Err(InputError::TooManyYears { given: years.len() });
        }
        years.sort_by_key(|y| y.year);
        if let Some(w) = years.windows(2).find(|w| w[0].year == w[1].year) {
            return Err(InputError::RepeatedYear { year: w[0].year });
        }
        let (first, last) = (years[0].year, years[years.len() - 1].year);
        check_span(first, last)?;
        Ok(Self(years))
    }

    pub fn as_slice(&self) -> &[YearFigures] {
        &self.0
    }
}

/// Refuses calendar years further apart than `MAX_YEARS` consecutive years.
pub(crate) fn check_span(first: u16, last: u16) -> Result<(), InputError> {
    if usize::from(last - first) >= MAX_YEARS {
        return Err(InputError::YearsTooFarApart { first, last });
    }
    Ok(())
}

impl From<Years> for Vec<YearFigures> {
    fn from(value: Years) -> Self {
        value.0
    }
}

/// The wire shape of one year. Parsed field by field so an error names the field.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawYear {
    year: i64,
    take_home_annual: i64,
    spending_annual: i64,
}

impl<'de> Deserialize<'de> for Years {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Vec::<RawYear>::deserialize(d)?;
        let years = raw
            .into_iter()
            .map(|r| YearFigures::new(r.year, r.take_home_annual, r.spending_annual))
            .collect::<Result<Vec<_>, _>>()
            .and_then(Years::new);
        years.map_err(|e| serde::de::Error::custom(format!("years: {e}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sex {
    Female,
    Male,
}

impl fmt::Display for Sex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Sex::Female => "female",
            Sex::Male => "male",
        })
    }
}

/// Monthly allowance to parents. The won value of each range is in `band.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AllowanceToParents {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "under_300k")]
    Under300k,
    #[serde(rename = "300k_to_700k")]
    From300kTo700k,
    #[serde(rename = "700k_to_1500k")]
    From700kTo1500k,
    #[serde(rename = "1500k_or_more", alias = "1500k_to_2500k")]
    From1500k,
    #[serde(rename = "2500k_to_4000k")]
    From2500kTo4000k,
    #[serde(rename = "4000k_or_more")]
    From4000k,
}

/// Monthly rent paid by bank transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RentByTransfer {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "under_500k")]
    Under500k,
    #[serde(rename = "500k_to_1m")]
    From500kTo1m,
    #[serde(rename = "1m_to_1500k")]
    From1mTo1500k,
    #[serde(rename = "1500k_or_more", alias = "1500k_to_2500k")]
    From1500k,
    #[serde(rename = "2500k_to_4000k")]
    From2500kTo4000k,
    #[serde(rename = "4000k_or_more")]
    From4000k,
}

/// Other regular monthly transfers, such as insurance or loan repayments. Not savings deposits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtherTransfers {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "under_300k")]
    Under300k,
    #[serde(rename = "300k_to_700k")]
    From300kTo700k,
    #[serde(rename = "700k_to_1500k")]
    From700kTo1500k,
    #[serde(rename = "1500k_or_more", alias = "1500k_to_2500k")]
    From1500k,
    #[serde(rename = "2500k_to_4000k")]
    From2500kTo4000k,
    #[serde(rename = "4000k_or_more")]
    From4000k,
}

/// What one partner types. Every field is a checked type, so a value that exists is valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartnerInput {
    pub net_assets: NetAssets,
    pub take_home_monthly: MonthlyWon,
    /// Card and cash spending together.
    pub spending_monthly: MonthlyWon,
    pub sex: Sex,
    pub birth_year: BirthYear,
    pub allowance_to_parents: AllowanceToParents,
    pub rent_by_transfer: RentByTransfer,
    pub other_transfers: OtherTransfers,
}

/// What one partner brings to a verified room: up to three 귀속 years of verified income, the
/// public-records checks, and the answers and net assets the partner types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedInput {
    pub years: Years,
    /// Current net assets. The phase 1 sources hold no asset data, so the partner types this
    /// value (Appendix F Q1). The shared tier sees it only rounded to a
    /// `NARROWEST_NET_ASSET_TIER` band.
    pub net_assets: NetAssets,
    pub sex: Sex,
    pub birth_year: BirthYear,
    pub allowance_to_parents: AllowanceToParents,
    pub rent_by_transfer: RentByTransfer,
    pub other_transfers: OtherTransfers,
    pub arrears: Arrears,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Tier {
    Growth,
    Stable,
    Prime,
    Premier,
}

/// Shown only to the partner it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateResult {
    /// The partner's single-person segment.
    pub segment: SegmentKey,
    /// How many of the segment's 99 one-percent cutoffs the net assets reach, 0 to 99,
    /// rounded down to a multiple of 5 for a published-scaled table.
    pub percentile: u8,
    /// "상위 N%": 100 minus `percentile`.
    pub top_percent: u8,
    pub source: String,
    /// The table's method. Absent in results stored before the field existed.
    #[serde(default, skip_serializing_if = "Method::is_microdata")]
    pub method: Method,
    /// The table's KOSIS attribution. Absent for a table without one and in results stored
    /// before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation: Option<Citation>,
    /// The Clean Pass checks this partner failed. Only in a verified room, and only in this
    /// partner's own result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_checks: Vec<CheckKind>,
}

/// Shown to both partners. Holds no exact amount or ratio of either partner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedReport {
    /// The two-person segment of the older partner's age band.
    pub segment: SegmentKey,
    pub tier: Tier,
    /// Estimated monthly savings capacity of the couple living together.
    pub estimated_monthly_savings: MoneyBand,
    /// That capacity over the couple's take-home pay.
    pub estimated_savings_rate: PercentBand,
    pub source: String,
    /// The table's method. Absent in reports stored before the field existed.
    #[serde(default, skip_serializing_if = "Method::is_microdata")]
    pub method: Method,
    /// The table's KOSIS attribution. Absent for a table without one and in reports stored
    /// before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation: Option<Citation>,
    /// The couple's three-year income view. Only in a verified report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub three_year: Option<ThreeYear>,
    /// The checks both partners took and whether all came back clear. Only in a verified
    /// report that took at least one check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_pass: Option<CleanPass>,
    /// Optional marriage, housing, dense combined net-asset band, and fixed-transfer plan
    /// persisted with self-typed room reports after individual inputs are wiped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Box<crate::plan::MarriagePlan>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    OutOfRange {
        field: &'static str,
        value: i64,
        min: i64,
        max: i64,
    },
    NoYears,
    TooManyYears {
        given: usize,
    },
    RepeatedYear {
        year: u16,
    },
    YearsTooFarApart {
        first: u16,
        last: u16,
    },
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::OutOfRange {
                field,
                value,
                min,
                max,
            } => write!(f, "{field} {value} is outside {min}..={max}"),
            InputError::NoYears => f.write_str("no year given, at least 1"),
            InputError::TooManyYears { given } => {
                write!(f, "{given} years given, at most {MAX_YEARS}")
            }
            InputError::RepeatedYear { year } => write!(f, "{year} appears twice"),
            InputError::YearsTooFarApart { first, last } => write!(
                f,
                "run from {first} to {last}, more than {MAX_YEARS} consecutive years"
            ),
        }
    }
}

impl std::error::Error for InputError {}
