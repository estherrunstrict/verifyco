use std::fmt;

use serde::{Deserialize, Serialize};

use crate::band::{MoneyBand, PercentBand};
use crate::table::{Citation, Method, SegmentKey};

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
    #[serde(rename = "1500k_or_more")]
    From1500k,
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
    #[serde(rename = "1500k_or_more")]
    From1500k,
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
    #[serde(rename = "1500k_or_more")]
    From1500k,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    OutOfRange {
        field: &'static str,
        value: i64,
        min: i64,
        max: i64,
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
        }
    }
}

impl std::error::Error for InputError {}
