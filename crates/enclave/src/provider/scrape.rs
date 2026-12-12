//! What a provider returns, and its conversion into the engine's verified input.
//!
//! Every scrape type zeroes itself on drop, prints no field under `Debug`, and implements no
//! `Serialize` (decision 3). Only `VerifiedInput` leaves this module, and only into the engine.
//!
//! `YearFigures`, `Years`, `Arrears`, `Check`, and `VerifiedInput` copy the shape P1 is building
//! in `engine` at the same time. They live here until the two branches meet, and then this module
//! uses the engine's types instead.

use std::fmt;

use engine::{
    AllowanceToParents, BirthYear, MAX_AMOUNT, NetAssets, OtherTransfers, RentByTransfer, Sex, Won,
};
use serde::Serialize;
use zeroize::{DefaultIsZeroes, Zeroize, ZeroizeOnDrop};

/// The records one 간편인증 session returned. A requested year whose document did not come back
/// holds `None` there.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Scrape {
    pub birth_year: u16,
    pub sex: ScrapedSex,
    pub years: Vec<ScrapedYear>,
    pub arrears: ScrapedArrears,
}

/// One 귀속 year's documents.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ScrapedYear {
    pub year: u16,
    /// 소득금액증명.
    pub income: Option<IncomeStatement>,
    /// 연말정산 신용카드·현금영수증 사용액 합계.
    pub card_and_cash: Option<i64>,
    /// 건강보험료 납부내역, the person's own share paid in the year.
    pub health_paid: Option<i64>,
}

/// 소득금액증명 for one year.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct IncomeStatement {
    /// 총급여 for a wage earner, or 소득금액 otherwise.
    pub income: i64,
    /// 결정세액. 지방소득세 is 10% of it on top.
    pub decided_tax: i64,
}

/// The public-record arrears flags (decision 7). `Some(true)` means arrears were found and
/// `None` means the product was not run.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ScrapedArrears {
    /// 국세 체납.
    pub national_tax: Option<bool>,
    /// 지방세 체납.
    pub local_tax: Option<bool>,
    /// 건강보험료 체납.
    pub health_premium: Option<bool>,
}

/// Sex as the provider reports it. `Missing` is the zeroed value.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ScrapedSex {
    #[default]
    Missing = 0,
    Female = 1,
    Male = 2,
}

impl DefaultIsZeroes for ScrapedSex {}

macro_rules! opaque_debug {
    ($($t:ident),*) => {$(
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($t), "(..)"))
            }
        }
    )*};
}
opaque_debug!(
    Scrape,
    ScrapedYear,
    IncomeStatement,
    ScrapedArrears,
    ScrapedSex
);

/// One 귀속 year of the figures the engine reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct YearFigures {
    year: u16,
    take_home_annual: Won,
    /// Card and cash spending together.
    spending_annual: Won,
}

impl YearFigures {
    pub fn new(year: u16, take_home_annual: i64, spending_annual: i64) -> Result<Self, YearsError> {
        let amount = |won: i64| (0..=MAX_AMOUNT).contains(&won).then_some(Won(won));
        if !(1900..=2100).contains(&year) {
            return Err(YearsError::OutOfRange { field: "year" });
        }
        Ok(Self {
            year,
            take_home_annual: amount(take_home_annual).ok_or(YearsError::OutOfRange {
                field: "take_home_annual",
            })?,
            spending_annual: amount(spending_annual).ok_or(YearsError::OutOfRange {
                field: "spending_annual",
            })?,
        })
    }

    pub fn year(&self) -> u16 {
        self.year
    }

    pub fn take_home_annual(&self) -> Won {
        self.take_home_annual
    }

    pub fn spending_annual(&self) -> Won {
        self.spending_annual
    }
}

/// One to three years, oldest first, no year twice, inside three consecutive years.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Years(Vec<YearFigures>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YearsError {
    Empty,
    TooMany,
    Repeated(u16),
    TooFarApart { first: u16, last: u16 },
    OutOfRange { field: &'static str },
}

impl fmt::Display for YearsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            YearsError::Empty => f.write_str("years: no year"),
            YearsError::TooMany => f.write_str("years: more than three"),
            YearsError::Repeated(year) => write!(f, "years: {year} appears twice"),
            YearsError::TooFarApart { first, last } => {
                write!(
                    f,
                    "years: {first} and {last} are more than three years apart"
                )
            }
            YearsError::OutOfRange { field } => write!(f, "{field} is out of range"),
        }
    }
}

impl Years {
    pub const MAX: usize = 3;

    pub fn new(mut years: Vec<YearFigures>) -> Result<Self, YearsError> {
        if years.is_empty() {
            return Err(YearsError::Empty);
        }
        if years.len() > Self::MAX {
            return Err(YearsError::TooMany);
        }
        years.sort_by_key(|y| y.year);
        if let Some(pair) = years.windows(2).find(|pair| pair[0].year == pair[1].year) {
            return Err(YearsError::Repeated(pair[0].year));
        }
        let (first, last) = (years[0].year, years[years.len() - 1].year);
        if usize::from(last - first) >= Self::MAX {
            return Err(YearsError::TooFarApart { first, last });
        }
        Ok(Self(years))
    }

    pub fn as_slice(&self) -> &[YearFigures] {
        &self.0
    }
}

/// The result of one public-record check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Clear,
    Found,
    NotChecked,
}

impl Check {
    fn from_flag(flag: Option<bool>) -> Self {
        match flag {
            Some(false) => Check::Clear,
            Some(true) => Check::Found,
            None => Check::NotChecked,
        }
    }
}

/// The Clean Pass checks for one partner. No amount, no date (decision 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Arrears {
    pub national_tax: Check,
    pub local_tax: Check,
    pub health_insurance: Check,
}

/// The three multiple-choice answers the person gives on the enclave page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Answers {
    pub allowance_to_parents: AllowanceToParents,
    pub rent_by_transfer: RentByTransfer,
    pub other_transfers: OtherTransfers,
}

/// One partner's verified input to the engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VerifiedInput {
    pub years: Years,
    pub net_assets: NetAssets,
    pub sex: Sex,
    pub birth_year: BirthYear,
    pub allowance_to_parents: AllowanceToParents,
    pub rent_by_transfer: RentByTransfer,
    pub other_transfers: OtherTransfers,
    pub arrears: Arrears,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    /// No requested year came back with all three documents.
    NoYears,
    /// A value is missing or outside its range. Names the field only.
    Invalid { field: &'static str },
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConvertError::NoYears => f.write_str("no year has every document"),
            ConvertError::Invalid { field } => write!(f, "invalid {field}"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// 국민연금's employee share in basis points for 귀속 years up to 2025: half of 9%.
pub const NATIONAL_PENSION_EMPLOYEE_BP: i64 = 450;

/// The 2025 국민연금법 amendment raises the total rate by 0.5 points a year from 2026 until it
/// reaches 13% in 2033. The employee pays half. Two known gaps, left to the operator: the
/// monthly earnings cap on contributions is not applied, so take-home is understated for high
/// earners, and a person with only business income pays the full rate, not the employee half.
pub fn national_pension_employee_bp(year: u16) -> i64 {
    let steps = i64::from(year.saturating_sub(2025)).min(8);
    NATIONAL_PENSION_EMPLOYEE_BP + 25 * steps
}

fn amount(value: i64, field: &'static str) -> Result<i64, ConvertError> {
    if (0..=MAX_AMOUNT).contains(&value) {
        Ok(value)
    } else {
        Err(ConvertError::Invalid { field })
    }
}

/// Take-home for one year: income minus 결정세액 and 지방소득세 (10% of it), minus the 건보 paid,
/// minus 국민연금 at the statutory employee rate. Never below zero. `None` when a document is
/// missing.
fn year_figures(year: &ScrapedYear) -> Result<Option<YearFigures>, ConvertError> {
    let (Some(statement), Some(card_and_cash), Some(health_paid)) =
        (&year.income, year.card_and_cash, year.health_paid)
    else {
        return Ok(None);
    };
    let income = amount(statement.income, "income")?;
    let decided_tax = amount(statement.decided_tax, "decided_tax")?;
    let health_paid = amount(health_paid, "health_paid")?;
    let card_and_cash = amount(card_and_cash, "card_and_cash")?;
    let local_tax = decided_tax / 10;
    let pension = income * national_pension_employee_bp(year.year) / 10_000;
    let take_home = (income - decided_tax - local_tax - health_paid - pension).max(0);
    YearFigures::new(year.year, take_home, card_and_cash)
        .map(Some)
        .map_err(|_| ConvertError::Invalid { field: "year" })
}

/// Turns a scrape into the engine's input. A year that lacks a document counts as missing. The
/// scrape is dropped, and so zeroed, before this returns.
pub fn to_verified_input(
    scrape: Scrape,
    answers: Answers,
    net_assets: NetAssets,
) -> Result<VerifiedInput, ConvertError> {
    let converted = convert(&scrape, answers, net_assets);
    drop(scrape);
    converted
}

fn convert(
    scrape: &Scrape,
    answers: Answers,
    net_assets: NetAssets,
) -> Result<VerifiedInput, ConvertError> {
    let mut figures = Vec::with_capacity(Years::MAX);
    for year in &scrape.years {
        if let Some(found) = year_figures(year)? {
            figures.push(found);
        }
    }
    let years = match Years::new(figures) {
        Ok(years) => years,
        Err(YearsError::Empty) => return Err(ConvertError::NoYears),
        Err(YearsError::OutOfRange { field }) => return Err(ConvertError::Invalid { field }),
        Err(_) => return Err(ConvertError::Invalid { field: "years" }),
    };
    let sex = match scrape.sex {
        ScrapedSex::Female => Sex::Female,
        ScrapedSex::Male => Sex::Male,
        ScrapedSex::Missing => return Err(ConvertError::Invalid { field: "sex" }),
    };
    let birth_year =
        BirthYear::new(i64::from(scrape.birth_year)).map_err(|_| ConvertError::Invalid {
            field: "birth_year",
        })?;
    Ok(VerifiedInput {
        years,
        net_assets,
        sex,
        birth_year,
        allowance_to_parents: answers.allowance_to_parents,
        rent_by_transfer: answers.rent_by_transfer,
        other_transfers: answers.other_transfers,
        arrears: Arrears {
            national_tax: Check::from_flag(scrape.arrears.national_tax),
            local_tax: Check::from_flag(scrape.arrears.local_tax),
            health_insurance: Check::from_flag(scrape.arrears.health_premium),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers() -> Answers {
        Answers {
            allowance_to_parents: AllowanceToParents::None,
            rent_by_transfer: RentByTransfer::None,
            other_transfers: OtherTransfers::None,
        }
    }

    fn full_year(year: u16, income: i64) -> ScrapedYear {
        ScrapedYear {
            year,
            income: Some(IncomeStatement {
                income,
                decided_tax: 2_000_000,
            }),
            card_and_cash: Some(18_000_000),
            health_paid: Some(1_800_000),
        }
    }

    fn scrape(years: Vec<ScrapedYear>) -> Scrape {
        Scrape {
            birth_year: 1993,
            sex: ScrapedSex::Male,
            years,
            arrears: ScrapedArrears {
                national_tax: Some(false),
                local_tax: Some(true),
                health_premium: None,
            },
        }
    }

    #[test]
    fn take_home_subtracts_taxes_premium_and_pension_to_the_won() {
        let input = to_verified_input(
            scrape(vec![full_year(2025, 50_000_000)]),
            answers(),
            NetAssets::new(0).unwrap(),
        )
        .unwrap();
        // 50,000,000 - 2,000,000 - 200,000 - 1,800,000 - 2,250,000 (4.5%)
        assert_eq!(
            input.years.as_slice(),
            &[YearFigures::new(2025, 43_750_000, 18_000_000).unwrap()]
        );
    }

    #[test]
    fn pension_rate_follows_the_2025_amendment() {
        assert_eq!(national_pension_employee_bp(2023), 450);
        assert_eq!(national_pension_employee_bp(2025), 450);
        assert_eq!(national_pension_employee_bp(2026), 475);
        assert_eq!(national_pension_employee_bp(2033), 650);
        assert_eq!(national_pension_employee_bp(2040), 650);
    }

    #[test]
    fn a_year_missing_any_document_is_left_out() {
        let mut no_card = full_year(2023, 40_000_000);
        no_card.card_and_cash = None;
        let mut no_income = full_year(2024, 40_000_000);
        no_income.income = None;
        let input = to_verified_input(
            scrape(vec![no_card, no_income, full_year(2025, 40_000_000)]),
            answers(),
            NetAssets::new(0).unwrap(),
        )
        .unwrap();
        let years: Vec<u16> = input.years.as_slice().iter().map(|y| y.year()).collect();
        assert_eq!(years, [2025]);
    }

    #[test]
    fn no_complete_year_is_refused() {
        let mut empty = full_year(2025, 1);
        empty.health_paid = None;
        assert_eq!(
            to_verified_input(scrape(vec![empty]), answers(), NetAssets::new(0).unwrap()),
            Err(ConvertError::NoYears)
        );
    }

    #[test]
    fn take_home_never_goes_below_zero() {
        let input = to_verified_input(
            scrape(vec![full_year(2025, 1_000_000)]),
            answers(),
            NetAssets::new(0).unwrap(),
        )
        .unwrap();
        assert_eq!(input.years.as_slice()[0].take_home_annual(), Won(0));
    }

    #[test]
    fn out_of_range_amounts_name_the_field() {
        let mut negative = full_year(2025, 50_000_000);
        negative.health_paid = Some(-1);
        assert_eq!(
            to_verified_input(
                scrape(vec![negative]),
                answers(),
                NetAssets::new(0).unwrap()
            ),
            Err(ConvertError::Invalid {
                field: "health_paid"
            })
        );
        let huge = full_year(2025, MAX_AMOUNT + 1);
        assert_eq!(
            to_verified_input(scrape(vec![huge]), answers(), NetAssets::new(0).unwrap()),
            Err(ConvertError::Invalid { field: "income" })
        );
    }

    #[test]
    fn flags_become_checks() {
        let input = to_verified_input(
            scrape(vec![full_year(2025, 50_000_000)]),
            answers(),
            NetAssets::new(0).unwrap(),
        )
        .unwrap();
        assert_eq!(
            input.arrears,
            Arrears {
                national_tax: Check::Clear,
                local_tax: Check::Found,
                health_insurance: Check::NotChecked,
            }
        );
    }

    #[test]
    fn a_repeated_year_is_refused() {
        assert_eq!(
            to_verified_input(
                scrape(vec![full_year(2025, 1), full_year(2025, 2)]),
                answers(),
                NetAssets::new(0).unwrap()
            ),
            Err(ConvertError::Invalid { field: "years" })
        );
    }

    #[test]
    fn years_new_refuses_zero_four_repeats_and_gaps() {
        let fig = |year| YearFigures::new(year, 1, 1).unwrap();
        assert_eq!(
            Years::new(vec![fig(2019), fig(2025)]),
            Err(YearsError::TooFarApart {
                first: 2019,
                last: 2025
            })
        );
        assert_eq!(
            YearFigures::new(0, 1, 1),
            Err(YearsError::OutOfRange { field: "year" })
        );
        assert_eq!(Years::new(vec![]), Err(YearsError::Empty));
        assert_eq!(
            Years::new(vec![fig(2022), fig(2023), fig(2024), fig(2025)]),
            Err(YearsError::TooMany)
        );
        assert_eq!(
            Years::new(vec![fig(2024), fig(2024)]),
            Err(YearsError::Repeated(2024))
        );
        let sorted = Years::new(vec![fig(2025), fig(2023)]).unwrap();
        assert_eq!(sorted.as_slice()[0].year(), 2023);
    }

    #[test]
    fn debug_prints_no_field() {
        let scrape = scrape(vec![full_year(2025, 50_000_000)]);
        assert_eq!(format!("{scrape:?}"), "Scrape(..)");
        assert_eq!(format!("{:?}", scrape.years[0]), "ScrapedYear(..)");
    }

    #[test]
    fn zeroize_clears_every_figure() {
        let mut scrape = scrape(vec![full_year(2025, 50_000_000)]);
        scrape.zeroize();
        assert!(scrape.years.is_empty());
        assert_eq!(scrape.birth_year, 0);
        assert!(scrape.sex == ScrapedSex::Missing);
        assert!(scrape.arrears.local_tax.is_none());
    }
}
