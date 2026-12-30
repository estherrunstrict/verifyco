use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use engine::{
    AllowanceToParents, NetAssets, OtherTransfers, PercentileTable, PrivateResult, RentByTransfer,
    Trend, Variation, VerifiedInput, verified_private_result,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::keys::{EnclaveKeys, decode_hex, encode_hex};
use crate::provider::scrape::{Answers, ConvertError, to_verified_input};
use crate::provider::{AuthMethod, CivilDate, Handle, Provider, ProviderError, Scrape, TaxYears};
use crate::secret::{Identity, Secret};
use crate::token::{
    CoarseError, CoarseInput, DisclosureChoice, Partner, PartnerHeader, PartnerToken, RoomId,
    TOKEN_VERSION, TokenError, UnixSeconds, VerifiedLevel, scrub_coarse_input,
};

pub const DEFAULT_SESSION_TTL_SECS: i64 = 10 * 60;
pub const DEFAULT_MAX_SESSIONS: usize = 4_096;

/// Clock abstraction so `start_auth` and `finish` always check fresh timestamps across `.await`
/// while unit tests remain deterministic with zero wall-clock sleeps.
pub trait Clock: Send + Sync {
    fn now(&self) -> UnixSeconds;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> UnixSeconds {
        UnixSeconds::now()
    }
}

/// Random 32-byte bearer session identifier (64 lowercase hex chars on the wire).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SessionId([u8; 32]);

impl SessionId {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        Self(bytes)
    }

    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }

    pub fn parse_hex(s: &str) -> Option<Self> {
        decode_hex::<32>(s).map(Self)
    }
}

impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionId(..)")
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for SessionId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse_hex(&s).ok_or_else(|| serde::de::Error::custom("invalid session_id"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSpec {
    pub room_id: RoomId,
    pub partner: Partner,
    pub level: VerifiedLevel,
    pub room_expires_at: UnixSeconds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_anchor_at: Option<UnixSeconds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionLimits {
    pub session_ttl_secs: i64,
    pub max_sessions: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthPoll {
    Pending,
    Approved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    Open,
    Authing,
    Collecting { approved: bool },
    Finishing,
    AwaitingDisclosure,
    ReadyToMint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub level: VerifiedLevel,
    pub phase: SessionPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalBand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_won: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_won: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalRateBand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_percent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_percent: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalYearSummary {
    pub year: u16,
    pub take_home_monthly: PersonalBand,
    pub spending_monthly: PersonalBand,
    pub savings_monthly: PersonalBand,
    pub take_home_meter: u8,
    pub spending_meter: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalHousingSummary {
    pub owned: bool,
    pub property_count: u8,
    pub official_price: PersonalBand,
    pub market_ref: PersonalBand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NhisGapSignal {
    Aligned,
    CurrentHigher,
    CurrentLower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NationalTaxAdvisory {
    Clear,
    MajorArrears,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalGrossSummary {
    pub annual_gross: PersonalBand,
    pub deduction_rate: PersonalRateBand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nhis_current_annual: Option<PersonalBand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nhis_gap: Option<NhisGapSignal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub institutional_savings_3y: Option<PersonalBand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub financial_asset_floor: Option<PersonalBand>,
    #[serde(default)]
    pub has_housing_loan_deduction: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_housing_debt: Option<PersonalBand>,
    #[serde(default)]
    pub detected_dependents: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub national_tax_advisory: Option<NationalTaxAdvisory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPrefill {
    pub savings_3y_floor_manwon: i64,
    pub institutional_savings_3y_manwon: i64,
    pub financial_asset_floor_manwon: i64,
    pub recommended_financial_manwon: i64,
    pub housing_market_ref_manwon: i64,
    pub housing_property_count: u8,
    pub has_housing_loan_deduction: bool,
    #[serde(default)]
    pub estimated_jeonse_debt_manwon: i64,
    #[serde(default)]
    pub estimated_mortgage_debt_manwon: i64,
    #[serde(default)]
    pub recommended_debt_manwon: i64,
    pub detected_dependents: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nhis_current_annual: Option<PersonalBand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nhis_gap: Option<NhisGapSignal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalFactSummary {
    pub average_take_home: PersonalBand,
    pub average_spending: PersonalBand,
    pub average_savings: PersonalBand,
    pub weak_year_savings: PersonalBand,
    pub savings_rate: PersonalRateBand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gross: Option<PersonalGrossSummary>,
    pub floor_retention_pct: u8,
    pub accum_1y: PersonalBand,
    pub accum_3y: PersonalBand,
    pub accum_5y: PersonalBand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation: Option<Variation>,
    pub years: Vec<PersonalYearSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub housing: Option<PersonalHousingSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_assets_band: Option<PersonalBand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance_to_parents: Option<AllowanceToParents>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rent_by_transfer: Option<RentByTransfer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_transfers: Option<OtherTransfers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_cohort_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishPreview {
    pub private_result: PrivateResult,
    pub requires_disclosure: bool,
    pub years_used: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner: Option<Partner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_facts: Option<PersonalFactSummary>,
}

const PERSONAL_MAN: i64 = 10_000;
const PERSONAL_FLOW_EDGES: [i64; 12] = [
    100 * PERSONAL_MAN,
    200 * PERSONAL_MAN,
    300 * PERSONAL_MAN,
    400 * PERSONAL_MAN,
    500 * PERSONAL_MAN,
    600 * PERSONAL_MAN,
    700 * PERSONAL_MAN,
    800 * PERSONAL_MAN,
    900 * PERSONAL_MAN,
    1000 * PERSONAL_MAN,
    1500 * PERSONAL_MAN,
    2000 * PERSONAL_MAN,
];
const PERSONAL_SAVINGS_EDGES: [i64; 7] = [
    0,
    100 * PERSONAL_MAN,
    200 * PERSONAL_MAN,
    300 * PERSONAL_MAN,
    500 * PERSONAL_MAN,
    700 * PERSONAL_MAN,
    1000 * PERSONAL_MAN,
];
const PERSONAL_RATE_EDGES: [i64; 6] = [0, 10, 20, 30, 40, 50];
const PERSONAL_DEDUCTION_EDGES: [i64; 7] = [5, 10, 15, 20, 25, 30, 35];
const PERSONAL_GROSS_ANNUAL_EDGES: [i64; 10] = [
    2_000 * PERSONAL_MAN,
    3_000 * PERSONAL_MAN,
    4_000 * PERSONAL_MAN,
    5_000 * PERSONAL_MAN,
    6_000 * PERSONAL_MAN,
    7_000 * PERSONAL_MAN,
    8_500 * PERSONAL_MAN,
    10_000 * PERSONAL_MAN,
    13_000 * PERSONAL_MAN,
    17_000 * PERSONAL_MAN,
];
const PERSONAL_ACCUM_EDGES: [i64; 10] = [
    0,
    1_500 * PERSONAL_MAN,
    3_000 * PERSONAL_MAN,
    5_000 * PERSONAL_MAN,
    8_000 * PERSONAL_MAN,
    12_000 * PERSONAL_MAN,
    18_000 * PERSONAL_MAN,
    25_000 * PERSONAL_MAN,
    35_000 * PERSONAL_MAN,
    50_000 * PERSONAL_MAN,
];
const PERSONAL_NET_ASSET_EDGES: [i64; 17] = [
    -5_000 * PERSONAL_MAN,
    0,
    2_000 * PERSONAL_MAN,
    5_000 * PERSONAL_MAN,
    8_000 * PERSONAL_MAN,
    12_000 * PERSONAL_MAN,
    16_000 * PERSONAL_MAN,
    20_000 * PERSONAL_MAN,
    25_000 * PERSONAL_MAN,
    30_000 * PERSONAL_MAN,
    35_000 * PERSONAL_MAN,
    42_000 * PERSONAL_MAN,
    50_000 * PERSONAL_MAN,
    65_000 * PERSONAL_MAN,
    80_000 * PERSONAL_MAN,
    100_000 * PERSONAL_MAN,
    150_000 * PERSONAL_MAN,
];

fn age_cohort_label_2026(birth_year: i64) -> String {
    let age = (2026_i64).saturating_sub(birth_year);
    match age {
        ..=24 => "20대 초반".to_owned(),
        25..=29 => "20대 후반".to_owned(),
        30..=34 => "30대 초반".to_owned(),
        35..=39 => "30대 후반".to_owned(),
        40..=44 => "40대 초반".to_owned(),
        45..=49 => "40대 후반".to_owned(),
        _ => "50대 이상".to_owned(),
    }
}
const PERSONAL_SCALE: i64 = 6;

fn band_from_edges(edges: &[i64], won: i64) -> PersonalBand {
    let k = edges.partition_point(|e| *e <= won);
    PersonalBand {
        from_won: k.checked_sub(1).map(|i| edges[i]),
        to_won: edges.get(k).copied(),
    }
}

fn rate_from_custom_edges(edges: &[i64], numerator: i64, denominator: i64) -> PersonalRateBand {
    let k = edges.partition_point(|e| {
        i128::from(*e) * i128::from(denominator) <= 100 * i128::from(numerator)
    });
    PersonalRateBand {
        from_percent: k.checked_sub(1).map(|i| edges[i]),
        to_percent: edges.get(k).copied(),
    }
}

fn rate_from_edges(numerator: i64, denominator: i64) -> PersonalRateBand {
    rate_from_custom_edges(&PERSONAL_RATE_EDGES, numerator, denominator)
}

fn allowance_mid(a: AllowanceToParents) -> i64 {
    PERSONAL_MAN
        * match a {
            AllowanceToParents::None => 0,
            AllowanceToParents::Under300k => 15,
            AllowanceToParents::From300kTo700k => 50,
            AllowanceToParents::From700kTo1500k => 110,
            AllowanceToParents::From1500k => 200,
            AllowanceToParents::From2500kTo4000k => 325,
            AllowanceToParents::From4000k => 450,
        }
}

fn rent_mid(r: RentByTransfer) -> i64 {
    PERSONAL_MAN
        * match r {
            RentByTransfer::None => 0,
            RentByTransfer::Under500k => 25,
            RentByTransfer::From500kTo1m => 75,
            RentByTransfer::From1mTo1500k => 125,
            RentByTransfer::From1500k => 200,
            RentByTransfer::From2500kTo4000k => 325,
            RentByTransfer::From4000k => 450,
        }
}

fn other_mid(o: OtherTransfers) -> i64 {
    PERSONAL_MAN
        * match o {
            OtherTransfers::None => 0,
            OtherTransfers::Under300k => 15,
            OtherTransfers::From300kTo700k => 50,
            OtherTransfers::From700kTo1500k => 110,
            OtherTransfers::From1500k => 200,
            OtherTransfers::From2500kTo4000k => 325,
            OtherTransfers::From4000k => 450,
        }
}

fn meter_pct(value: i64, max_flow: i64) -> u8 {
    if value <= 0 || max_flow <= 0 {
        return 0;
    }
    let raw = ((value.saturating_mul(100)) / max_flow).clamp(8, 100);
    raw as u8
}

const PERSONAL_HOUSING_EDGES: [i64; 10] = [
    10_000 * PERSONAL_MAN,  // 1억
    20_000 * PERSONAL_MAN,  // 2억
    30_000 * PERSONAL_MAN,  // 3억
    50_000 * PERSONAL_MAN,  // 5억
    70_000 * PERSONAL_MAN,  // 7억
    90_000 * PERSONAL_MAN,  // 9억
    120_000 * PERSONAL_MAN, // 12억
    150_000 * PERSONAL_MAN, // 15억
    200_000 * PERSONAL_MAN, // 20억
    300_000 * PERSONAL_MAN, // 30억
];

fn summarize_personal_housing(
    h: &crate::provider::scrape::ScrapedHousing,
) -> PersonalHousingSummary {
    let owned = h.property_count > 0 && h.official_price_won > 0;
    PersonalHousingSummary {
        owned,
        property_count: h.property_count,
        official_price: band_from_edges(&PERSONAL_HOUSING_EDGES, h.official_price_won),
        market_ref: band_from_edges(&PERSONAL_HOUSING_EDGES, h.market_ref_won),
    }
}

fn summarize_personal_gross(scrape: &Scrape) -> Option<PersonalGrossSummary> {
    let mut sum_gross: i128 = 0;
    let mut sum_deduction: i128 = 0;
    let mut count: i128 = 0;
    let mut latest_gross: Option<i64> = None;
    for yr in &scrape.years {
        let (Some(stmt), Some(_card), Some(health_paid)) =
            (&yr.income, yr.card_and_cash, yr.health_paid)
        else {
            continue;
        };
        if stmt.income < 0 || stmt.decided_tax < 0 || health_paid < 0 {
            continue;
        }
        latest_gross = Some(stmt.income);
        let gross = i128::from(stmt.income);
        let decided = i128::from(stmt.decided_tax);
        let local = decided / 10;
        let pension = gross
            * i128::from(crate::provider::scrape::national_pension_employee_bp(
                yr.year,
            ))
            / 10_000;
        let deduction = (decided + local + i128::from(health_paid) + pension).min(gross);
        sum_gross += gross;
        sum_deduction += deduction;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    let mean_gross = (sum_gross / count).clamp(0, i128::from(engine::MAX_AMOUNT)) as i64;
    let denom_scaled = (sum_gross / 1_000).max(1).min(i128::from(i64::MAX)) as i64;
    let numer_scaled = (sum_deduction / 1_000).clamp(0, i128::from(i64::MAX)) as i64;

    let nhis_current_annual = scrape
        .signals
        .nhis_current_annual_wage_est
        .filter(|&w| w > 0)
        .map(|w| band_from_edges(&PERSONAL_GROSS_ANNUAL_EDGES, w));
    let nhis_gap = match (scrape.signals.nhis_current_annual_wage_est, latest_gross) {
        (Some(cur), Some(prev)) if cur > 0 && prev > 0 => {
            if i128::from(cur) * 100 >= i128::from(prev) * 110 {
                Some(NhisGapSignal::CurrentHigher)
            } else if i128::from(cur) * 100 <= i128::from(prev) * 90 {
                Some(NhisGapSignal::CurrentLower)
            } else {
                Some(NhisGapSignal::Aligned)
            }
        }
        _ => None,
    };
    let institutional_savings_3y = (scrape.signals.institutional_savings_3y_won > 0).then(|| {
        band_from_edges(
            &PERSONAL_ACCUM_EDGES,
            scrape.signals.institutional_savings_3y_won,
        )
    });
    let financial_asset_floor = (scrape.signals.financial_income_annual_max_won >= 20_000_000)
        .then(|| {
            let floor_won = scrape
                .signals
                .financial_income_annual_max_won
                .saturating_mul(20); // conservative 5.0% yield floor
            band_from_edges(&PERSONAL_ACCUM_EDGES, floor_won)
        });

    let total_housing_debt_est = scrape
        .signals
        .estimated_jeonse_debt_won
        .saturating_add(scrape.signals.estimated_mortgage_debt_won);
    let estimated_housing_debt = (total_housing_debt_est > 0)
        .then(|| band_from_edges(&PERSONAL_ACCUM_EDGES, total_housing_debt_est));

    let national_tax_advisory = scrape.signals.national_tax_major_arrears.map(|flagged| {
        if flagged {
            NationalTaxAdvisory::MajorArrears
        } else {
            NationalTaxAdvisory::Clear
        }
    });

    Some(PersonalGrossSummary {
        annual_gross: band_from_edges(&PERSONAL_GROSS_ANNUAL_EDGES, mean_gross),
        deduction_rate: rate_from_custom_edges(
            &PERSONAL_DEDUCTION_EDGES,
            numer_scaled,
            denom_scaled,
        ),
        nhis_current_annual,
        nhis_gap,
        institutional_savings_3y,
        financial_asset_floor,
        has_housing_loan_deduction: scrape.signals.has_housing_loan_deduction,
        estimated_housing_debt,
        detected_dependents: scrape.signals.detected_dependents,
        national_tax_advisory,
    })
}

fn build_session_prefill(scrape: &Scrape) -> SessionPrefill {
    let mut net_sav_3y_won: i64 = 0;
    for yr in &scrape.years {
        let (Some(stmt), Some(card), Some(health)) = (&yr.income, yr.card_and_cash, yr.health_paid)
        else {
            continue;
        };
        let local = stmt.decided_tax / 10;
        let pension =
            stmt.income * crate::provider::scrape::national_pension_employee_bp(yr.year) / 10_000;
        let take_home = (stmt.income - stmt.decided_tax - local - health - pension).max(0);
        net_sav_3y_won = net_sav_3y_won.saturating_add((take_home - card).max(0));
    }
    let round_100man = |won: i64| ((won.max(0) / PERSONAL_MAN) / 100) * 100;
    let savings_3y_floor_manwon = round_100man(net_sav_3y_won);
    let institutional_savings_3y_manwon =
        (scrape.signals.institutional_savings_3y_won.max(0)) / PERSONAL_MAN;
    let financial_asset_floor_manwon =
        if scrape.signals.financial_income_annual_max_won >= 20_000_000 {
            round_100man(
                scrape
                    .signals
                    .financial_income_annual_max_won
                    .saturating_mul(20),
            )
        } else {
            0
        };
    let (housing_market_ref_manwon, housing_property_count) = scrape
        .housing
        .as_ref()
        .filter(|h| h.property_count > 0 && h.market_ref_won > 0)
        .map_or((0, 0), |h| {
            (round_100man(h.market_ref_won), h.property_count)
        });
    let estimated_jeonse_debt_manwon = round_100man(scrape.signals.estimated_jeonse_debt_won);
    let estimated_mortgage_debt_manwon = round_100man(scrape.signals.estimated_mortgage_debt_won);
    // Pair Jeonse loan principal with its returning Jeonse security deposit floor (>= 100% of loan
    // principal) in `#q-fin-total` ("예적금·주식·채권·코인·보증금") so renters never get a negative
    // net-asset distortion; auto-subtract mortgage principal whenever WeTax home value is present.
    let base_financial_floor = savings_3y_floor_manwon
        .max(institutional_savings_3y_manwon)
        .max(financial_asset_floor_manwon);
    let recommended_financial_manwon =
        base_financial_floor.saturating_add(estimated_jeonse_debt_manwon);
    let auto_mortgage_manwon = if housing_property_count > 0 {
        estimated_mortgage_debt_manwon
    } else {
        0
    };
    let recommended_debt_manwon = estimated_jeonse_debt_manwon.saturating_add(auto_mortgage_manwon);

    let gross = summarize_personal_gross(scrape);
    SessionPrefill {
        savings_3y_floor_manwon,
        institutional_savings_3y_manwon,
        financial_asset_floor_manwon,
        recommended_financial_manwon,
        housing_market_ref_manwon,
        housing_property_count,
        has_housing_loan_deduction: scrape.signals.has_housing_loan_deduction,
        estimated_jeonse_debt_manwon,
        estimated_mortgage_debt_manwon,
        recommended_debt_manwon,
        detected_dependents: scrape.signals.detected_dependents,
        nhis_current_annual: gross.and_then(|g| g.nhis_current_annual),
        nhis_gap: gross.and_then(|g| g.nhis_gap),
    }
}

fn summarize_personal_facts(
    v: &VerifiedInput,
    housing: Option<PersonalHousingSummary>,
    gross: Option<PersonalGrossSummary>,
) -> PersonalFactSummary {
    let slice = v.years.as_slice();
    let n = slice.len() as i64;
    let extra_outflow = allowance_mid(v.allowance_to_parents)
        + other_mid(v.other_transfers)
        + rent_mid(v.rent_by_transfer);

    let mut raw_rows: Vec<(u16, i64, i64, i64)> = Vec::with_capacity(slice.len());
    let mut max_flow: i64 = 1;
    let mut sum_th_scaled: i64 = 0;
    let mut sum_sp_scaled: i64 = 0;
    let mut sum_sav_scaled: i64 = 0;
    let mut min_sav_scaled: i64 = i64::MAX;

    for y in slice {
        let th = y.take_home_annual().won().0 / 12;
        let sp = (y.spending_annual().won().0 / 12).saturating_add(extra_outflow);
        let sav = th - sp;
        max_flow = max_flow.max(th).max(sp);
        let th_s = th * PERSONAL_SCALE;
        let sp_s = sp * PERSONAL_SCALE;
        let sav_s = sav * PERSONAL_SCALE;
        sum_th_scaled += th_s;
        sum_sp_scaled += sp_s;
        sum_sav_scaled += sav_s;
        min_sav_scaled = min_sav_scaled.min(sav_s);
        raw_rows.push((y.year(), th, sp, sav));
    }

    let years: Vec<PersonalYearSummary> = raw_rows
        .iter()
        .map(|&(year, th, sp, sav)| PersonalYearSummary {
            year,
            take_home_monthly: band_from_edges(&PERSONAL_FLOW_EDGES, th),
            spending_monthly: band_from_edges(&PERSONAL_FLOW_EDGES, sp),
            savings_monthly: band_from_edges(&PERSONAL_SAVINGS_EDGES, sav),
            take_home_meter: meter_pct(th, max_flow),
            spending_meter: meter_pct(sp, max_flow),
        })
        .collect();

    let (variation, trend) = if slice.len() >= 2 {
        let deviation = raw_rows
            .iter()
            .map(|&(_, th, _, _)| (n * th * PERSONAL_SCALE - sum_th_scaled).abs())
            .max()
            .unwrap_or(0);
        let var = if 100 * i128::from(deviation) >= 25 * i128::from(sum_th_scaled) {
            Variation::Large
        } else if 100 * i128::from(deviation) >= 10 * i128::from(sum_th_scaled) {
            Variation::Medium
        } else {
            Variation::Small
        };
        let first_th = raw_rows[0].1;
        let last_th = raw_rows[raw_rows.len() - 1].1;
        let change = 100 * (i128::from(last_th) - i128::from(first_th));
        let edge = 5 * i128::from(first_th);
        let tr = if change >= edge {
            Trend::Rising
        } else if change <= -edge {
            Trend::Falling
        } else {
            Trend::Flat
        };
        (Some(var), Some(tr))
    } else {
        (None, None)
    };

    let denom = (PERSONAL_SCALE * n).max(1);
    let mean_sav_monthly = sum_sav_scaled.div_euclid(denom);
    let floor_sav_monthly = min_sav_scaled.div_euclid(PERSONAL_SCALE);
    let floor_retention_pct = if mean_sav_monthly <= 0 {
        0
    } else {
        ((floor_sav_monthly.max(0).saturating_mul(100)) / mean_sav_monthly).clamp(0, 100) as u8
    };
    PersonalFactSummary {
        average_take_home: band_from_edges(&PERSONAL_FLOW_EDGES, sum_th_scaled.div_euclid(denom)),
        average_spending: band_from_edges(&PERSONAL_FLOW_EDGES, sum_sp_scaled.div_euclid(denom)),
        average_savings: band_from_edges(&PERSONAL_SAVINGS_EDGES, mean_sav_monthly),
        weak_year_savings: band_from_edges(&PERSONAL_SAVINGS_EDGES, floor_sav_monthly),
        savings_rate: rate_from_edges(sum_sav_scaled, sum_th_scaled.max(1)),
        gross,
        floor_retention_pct,
        accum_1y: band_from_edges(&PERSONAL_ACCUM_EDGES, mean_sav_monthly.saturating_mul(12)),
        accum_3y: band_from_edges(&PERSONAL_ACCUM_EDGES, mean_sav_monthly.saturating_mul(36)),
        accum_5y: band_from_edges(&PERSONAL_ACCUM_EDGES, mean_sav_monthly.saturating_mul(60)),
        trend,
        variation,
        years,
        housing,
        net_assets_band: Some(band_from_edges(
            &PERSONAL_NET_ASSET_EDGES,
            v.net_assets.won().0,
        )),
        allowance_to_parents: Some(v.allowance_to_parents),
        rent_by_transfer: Some(v.rent_by_transfer),
        other_transfers: Some(v.other_transfers),
        age_cohort_label: Some(age_cohort_label_2026(i64::from(v.birth_year.get()))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionError {
    NotFound,
    Expired,
    RoomExpired,
    CapacityReached,
    AlreadyStarted,
    AuthNotStarted,
    AnswersRequired,
    AlreadyFinished,
    DisclosureRequired,
    NotFlagged,
    InvalidState,
    InvalidSpec,
    Provider(ProviderError),
    Convert(ConvertError),
    Coarse(CoarseError),
    MissingSegment,
    Token(TokenError),
}

impl SessionError {
    pub fn code(self) -> &'static str {
        match self {
            SessionError::NotFound => "session_not_found",
            SessionError::Expired => "session_expired",
            SessionError::RoomExpired => "room_expired",
            SessionError::CapacityReached => "enclave_busy",
            SessionError::AlreadyStarted => "already_started",
            SessionError::AuthNotStarted => "auth_not_started",
            SessionError::AnswersRequired => "answers_required",
            SessionError::AlreadyFinished => "already_finished",
            SessionError::DisclosureRequired => "disclosure_required",
            SessionError::NotFlagged => "not_flagged",
            SessionError::InvalidState => "invalid_state",
            SessionError::InvalidSpec => "invalid_request",
            SessionError::Provider(err) => err.code(),
            SessionError::Convert(ConvertError::NoYears) => "no_years",
            SessionError::Convert(ConvertError::Invalid { .. }) => "invalid_scrape",
            SessionError::Coarse(CoarseError::MissingRequiredCheck(_)) => "missing_check",
            SessionError::Coarse(CoarseError::InvalidYear) => "invalid_scrape",
            SessionError::MissingSegment => "missing_segment",
            SessionError::Token(err) => err.code(),
        }
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for SessionError {}

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct SecretAnswers {
    answers: Answers,
    net_assets_won: Zeroizing<i64>,
    spending_monthly_won: Zeroizing<Option<i64>>,
}

impl SecretAnswers {
    fn new(answers: Answers, net_assets: NetAssets, spending_monthly_won: Option<i64>) -> Self {
        Self {
            answers,
            net_assets_won: Zeroizing::new(net_assets.won().0),
            spending_monthly_won: Zeroizing::new(spending_monthly_won),
        }
    }

    fn take(&self) -> (Answers, NetAssets, Option<i64>) {
        let net_assets = NetAssets::new(*self.net_assets_won).expect("validated on entry");
        (self.answers, net_assets, *self.spending_monthly_won)
    }
}

/// Serialized coarse input kept in a `Zeroizing<Vec<u8>>` so dropping an abandoned session
/// deterministically zeroes heap memory even though `engine::VerifiedInput` has no `Zeroize`.
struct ZeroizedCoarseInput {
    bytes: Zeroizing<Vec<u8>>,
    years_used: u8,
}

impl ZeroizedCoarseInput {
    fn pack(input: &CoarseInput) -> Result<Self, TokenError> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(input.as_verified()).map_err(|_| TokenError::Malformed)?,
        );
        Ok(Self {
            bytes,
            years_used: input.years_used(),
        })
    }

    fn unpack(
        &self,
        expected_checks: &std::collections::BTreeSet<engine::CheckKind>,
    ) -> Result<CoarseInput, TokenError> {
        let verified: VerifiedInput =
            serde_json::from_slice(&self.bytes).map_err(|_| TokenError::Malformed)?;
        CoarseInput::from_sealed_verified(verified, expected_checks)
    }
}

enum FetchOutcome {
    Ready(Result<Scrape, ProviderError>),
    Expired,
}

enum FetchSlot {
    Pending {
        fetch_rx: oneshot::Receiver<FetchOutcome>,
        _fetch_task: AbortOnDrop,
    },
    Ready(Scrape),
}

enum SessionState {
    Open,
    Authing,
    Collecting {
        fetch: FetchSlot,
    },
    Finishing,
    AwaitingDisclosure {
        input: ZeroizedCoarseInput,
        housing: Option<PersonalHousingSummary>,
        gross: Option<PersonalGrossSummary>,
    },
    ReadyToMint {
        input: ZeroizedCoarseInput,
        disclosure: DisclosureChoice,
        flagged: bool,
        housing: Option<PersonalHousingSummary>,
        gross: Option<PersonalGrossSummary>,
    },
}

const MAX_AUTH_RESETS_PER_SESSION: u8 = 4;

struct SessionEntry {
    spec: SessionSpec,
    expires_at: UnixSeconds,
    answers: Option<SecretAnswers>,
    auth_resets: u8,
    state: SessionState,
}

#[derive(Default)]
struct SessionMap {
    entries: HashMap<SessionId, SessionEntry>,
}

impl SessionMap {
    fn evict_expired(&mut self, now: UnixSeconds) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, entry| now < entry.expires_at);
        before - self.entries.len()
    }

    fn get_live_mut(
        &mut self,
        id: &SessionId,
        now: UnixSeconds,
    ) -> Result<&mut SessionEntry, SessionError> {
        let expired = match self.entries.get(id) {
            None => return Err(SessionError::NotFound),
            Some(entry) => now >= entry.expires_at,
        };
        if expired {
            self.entries.remove(id);
            return Err(SessionError::Expired);
        }
        Ok(self.entries.get_mut(id).expect("checked present"))
    }
}

struct RemoveOnDrop<'a> {
    store: &'a SessionStore,
    id: SessionId,
    armed: bool,
}

impl<'a> RemoveOnDrop<'a> {
    fn arm(store: &'a SessionStore, id: SessionId) -> Self {
        Self {
            store,
            id,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RemoveOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.store.lock().entries.remove(&self.id);
        }
    }
}

/// Pure in-memory session store. Never touches disk or logs, and never holds its mutex across `.await`.
pub struct SessionStore {
    provider: Arc<dyn Provider>,
    table: Arc<PercentileTable>,
    limits: SessionLimits,
    clock: Arc<dyn Clock>,
    map: Mutex<SessionMap>,
}

impl SessionStore {
    pub const DEFAULT_LIMITS: SessionLimits = SessionLimits {
        session_ttl_secs: DEFAULT_SESSION_TTL_SECS,
        max_sessions: DEFAULT_MAX_SESSIONS,
    };

    pub fn new(
        provider: Arc<dyn Provider>,
        table: Arc<PercentileTable>,
        limits: SessionLimits,
    ) -> Self {
        Self::with_clock(provider, table, limits, Arc::new(SystemClock))
    }

    pub fn with_clock(
        provider: Arc<dyn Provider>,
        table: Arc<PercentileTable>,
        limits: SessionLimits,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            provider,
            table,
            limits,
            clock,
            map: Mutex::new(SessionMap::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, SessionMap> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn create(&self, spec: SessionSpec) -> Result<(SessionId, UnixSeconds), SessionError> {
        let now = self.clock.now();
        if self.limits.session_ttl_secs <= 0 {
            return Err(SessionError::InvalidSpec);
        }
        if spec.room_expires_at <= now {
            return Err(SessionError::RoomExpired);
        }
        let expires_at = now
            .checked_add_secs(self.limits.session_ttl_secs)
            .ok_or(SessionError::InvalidSpec)?;

        let mut map = self.lock();
        if map.entries.len() >= self.limits.max_sessions {
            map.evict_expired(now);
            if map.entries.len() >= self.limits.max_sessions {
                return Err(SessionError::CapacityReached);
            }
        }
        let id = SessionId::generate();
        map.entries.insert(
            id.clone(),
            SessionEntry {
                spec,
                expires_at,
                answers: None,
                auth_resets: 0,
                state: SessionState::Open,
            },
        );
        Ok((id, expires_at))
    }

    pub async fn start_auth(
        &self,
        id: &SessionId,
        identity: Secret<Identity>,
        method: AuthMethod,
    ) -> Result<Handle, SessionError> {
        let now_before = self.clock.now();
        let (expires_at, room_anchor_at) = {
            let mut map = self.lock();
            let entry = map.get_live_mut(id, now_before)?;
            match entry.state {
                SessionState::Open => {
                    entry.state = SessionState::Authing;
                    (entry.expires_at, entry.spec.room_anchor_at)
                }
                _ => return Err(SessionError::AlreadyStarted),
            }
        };

        let mut cleanup = RemoveOnDrop::arm(self, id.clone());
        let pending = match self.provider.start(&identity, method).await {
            Ok(pending) => {
                drop(identity);
                pending
            }
            Err(err) => {
                drop(identity);
                let now_err = self.clock.now();
                let expired = {
                    let mut map = self.lock();
                    match map.get_live_mut(id, now_err) {
                        Ok(entry) if matches!(entry.state, SessionState::Authing) => {
                            entry.state = SessionState::Open;
                            cleanup.disarm();
                            false
                        }
                        Err(SessionError::Expired) => {
                            cleanup.disarm();
                            true
                        }
                        _ => false,
                    }
                };
                if expired {
                    return Err(SessionError::Expired);
                }
                return Err(SessionError::Provider(err));
            }
        };

        let now_after = self.clock.now();
        let remaining_secs = expires_at.0.saturating_sub(now_after.0);
        if remaining_secs <= 0 {
            return Err(SessionError::Expired);
        }
        let remaining = Duration::from_secs(remaining_secs as u64);
        let handle = pending.handle().clone();
        let tax_years = TaxYears::last_three(CivilDate::from_unix_korea(
            room_anchor_at.unwrap_or(now_after).0,
        ));
        let (tx, rx) = oneshot::channel();
        let provider = Arc::clone(&self.provider);
        let task = AbortOnDrop(tokio::spawn(async move {
            let outcome =
                match tokio::time::timeout(remaining, provider.fetch(pending, tax_years)).await {
                    Ok(res) => FetchOutcome::Ready(res),
                    Err(_) => FetchOutcome::Expired,
                };
            let _ = tx.send(outcome);
        }));

        let res = {
            let mut map = self.lock();
            match map.get_live_mut(id, now_after) {
                Ok(entry) if matches!(entry.state, SessionState::Authing) => {
                    entry.state = SessionState::Collecting {
                        fetch: FetchSlot::Pending {
                            fetch_rx: rx,
                            _fetch_task: task,
                        },
                    };
                    Ok(())
                }
                Ok(_) => Err(SessionError::InvalidState),
                Err(err) => Err(err),
            }
        };
        res?;
        cleanup.disarm();
        Ok(handle)
    }

    /// Cancels an in-flight `Collecting { Pending }` 간편인증 attempt (aborting its background
    /// fetch task on drop) and re-opens the session so the user can pick another auth app or fix
    /// a mistyped phone number without losing their room.
    pub fn reset_auth(&self, id: &SessionId) -> Result<(), SessionError> {
        let now = self.clock.now();
        let mut map = self.lock();
        let entry = map.get_live_mut(id, now)?;
        match &entry.state {
            SessionState::Open => Ok(()),
            SessionState::Collecting {
                fetch: FetchSlot::Pending { .. },
            } if entry.auth_resets < MAX_AUTH_RESETS_PER_SESSION => {
                entry.auth_resets += 1;
                entry.state = SessionState::Open;
                Ok(())
            }
            _ => Err(SessionError::InvalidState),
        }
    }

    pub fn inspect(&self, id: &SessionId) -> Result<SessionSnapshot, SessionError> {
        let now = self.clock.now();
        let mut map = self.lock();
        let entry = map.get_live_mut(id, now)?;
        let phase = match &entry.state {
            SessionState::Open => SessionPhase::Open,
            SessionState::Authing => SessionPhase::Authing,
            SessionState::Collecting { fetch } => SessionPhase::Collecting {
                approved: matches!(fetch, FetchSlot::Ready(_)),
            },
            SessionState::Finishing => SessionPhase::Finishing,
            SessionState::AwaitingDisclosure { .. } => SessionPhase::AwaitingDisclosure,
            SessionState::ReadyToMint { .. } => SessionPhase::ReadyToMint,
        };
        Ok(SessionSnapshot {
            level: entry.spec.level.clone(),
            phase,
        })
    }

    pub fn poll_auth(&self, id: &SessionId) -> Result<AuthPoll, SessionError> {
        let now = self.clock.now();
        let mut map = self.lock();
        let outcome = {
            let entry = map.get_live_mut(id, now)?;
            match &mut entry.state {
                SessionState::Open => {
                    return Err(SessionError::AuthNotStarted);
                }
                SessionState::Authing => {
                    return Ok(AuthPoll::Pending);
                }
                SessionState::Finishing
                | SessionState::AwaitingDisclosure { .. }
                | SessionState::ReadyToMint { .. } => {
                    return Ok(AuthPoll::Approved);
                }
                SessionState::Collecting { fetch } => match fetch {
                    FetchSlot::Ready(_) => return Ok(AuthPoll::Approved),
                    FetchSlot::Pending { fetch_rx, .. } => match fetch_rx.try_recv() {
                        Err(oneshot::error::TryRecvError::Empty) => {
                            return Ok(AuthPoll::Pending);
                        }
                        Ok(FetchOutcome::Ready(Ok(scrape))) => {
                            *fetch = FetchSlot::Ready(scrape);
                            return Ok(AuthPoll::Approved);
                        }
                        Ok(FetchOutcome::Ready(Err(err))) => Err(SessionError::Provider(err)),
                        Ok(FetchOutcome::Expired) => Err(SessionError::Expired),
                        Err(oneshot::error::TryRecvError::Closed) => {
                            Err(SessionError::Provider(ProviderError::Unavailable))
                        }
                    },
                },
            }
        };
        map.entries.remove(id);
        outcome
    }

    pub fn prefill(&self, id: &SessionId) -> Result<Option<SessionPrefill>, SessionError> {
        let _ = self.poll_auth(id)?;
        let now = self.clock.now();
        let mut map = self.lock();
        let entry = map.get_live_mut(id, now)?;
        match &entry.state {
            SessionState::Collecting {
                fetch: FetchSlot::Ready(scrape),
            } => Ok(Some(build_session_prefill(scrape))),
            _ => Ok(None),
        }
    }

    pub fn set_answers(
        &self,
        id: &SessionId,
        answers: Answers,
        net_assets: NetAssets,
    ) -> Result<(), SessionError> {
        self.set_answers_with_spending(id, answers, net_assets, None)
    }

    pub fn set_answers_with_spending(
        &self,
        id: &SessionId,
        answers: Answers,
        net_assets: NetAssets,
        spending_monthly_won: Option<i64>,
    ) -> Result<(), SessionError> {
        if let Some(m) = spending_monthly_won
            && !(0..=engine::MAX_AMOUNT / 12).contains(&m)
        {
            return Err(SessionError::Convert(crate::ConvertError::Invalid {
                field: "card_and_cash",
            }));
        }
        let now = self.clock.now();
        let mut map = self.lock();
        let entry = map.get_live_mut(id, now)?;
        match entry.state {
            SessionState::Open | SessionState::Authing | SessionState::Collecting { .. } => {
                entry.answers = Some(SecretAnswers::new(
                    answers,
                    net_assets,
                    spending_monthly_won,
                ));
                Ok(())
            }
            SessionState::Finishing
            | SessionState::AwaitingDisclosure { .. }
            | SessionState::ReadyToMint { .. } => Err(SessionError::AlreadyFinished),
        }
    }

    pub async fn finish(&self, id: &SessionId) -> Result<FinishPreview, SessionError> {
        let now_before = self.clock.now();
        let (
            fetch,
            answers,
            net_assets,
            spending_monthly_won,
            requested_checks,
            partner,
            expires_at,
        ) = {
            let mut map = self.lock();
            let entry = map.get_live_mut(id, now_before)?;
            match &entry.state {
                SessionState::Open | SessionState::Authing => {
                    return Err(SessionError::AuthNotStarted);
                }
                SessionState::Finishing
                | SessionState::AwaitingDisclosure { .. }
                | SessionState::ReadyToMint { .. } => {
                    return Err(SessionError::AlreadyFinished);
                }
                SessionState::Collecting { .. } => {}
            }
            let Some(secret_answers) = entry.answers.as_ref() else {
                return Err(SessionError::AnswersRequired);
            };
            let (answers, net_assets, spending_monthly_won) = secret_answers.take();
            let requested_checks = entry.spec.level.checks.clone();
            let partner = entry.spec.partner;
            let expires_at = entry.expires_at;
            let old = std::mem::replace(&mut entry.state, SessionState::Finishing);
            let SessionState::Collecting { fetch } = old else {
                unreachable!("matched Collecting above");
            };
            (
                fetch,
                answers,
                net_assets,
                spending_monthly_won,
                requested_checks,
                partner,
                expires_at,
            )
        };

        let mut cleanup = RemoveOnDrop::arm(self, id.clone());
        let mut scrape = match fetch {
            FetchSlot::Ready(scrape) => scrape,
            FetchSlot::Pending {
                fetch_rx,
                _fetch_task,
            } => {
                let remaining_secs = expires_at.0.saturating_sub(now_before.0);
                if remaining_secs <= 0 {
                    return Err(SessionError::Expired);
                }
                match tokio::time::timeout(Duration::from_secs(remaining_secs as u64), fetch_rx)
                    .await
                {
                    Ok(Ok(FetchOutcome::Ready(Ok(scrape)))) => scrape,
                    Ok(Ok(FetchOutcome::Ready(Err(err)))) => {
                        return Err(SessionError::Provider(err));
                    }
                    Ok(Ok(FetchOutcome::Expired)) => return Err(SessionError::Expired),
                    Ok(Err(_)) => return Err(SessionError::Provider(ProviderError::Unavailable)),
                    Err(_) => return Err(SessionError::Expired),
                }
            }
        };

        let now_after = self.clock.now();
        if now_after >= expires_at {
            drop(scrape);
            return Err(SessionError::Expired);
        }

        if let Some(monthly) = spending_monthly_won {
            let annual = monthly.saturating_mul(12);
            for yr in &mut scrape.years {
                if yr.card_and_cash == Some(0) {
                    yr.card_and_cash = Some(annual);
                }
            }
        }

        let housing_summary = scrape.housing.as_ref().map(summarize_personal_housing);
        let gross_summary = summarize_personal_gross(&scrape);
        let verified =
            to_verified_input(scrape, answers, net_assets).map_err(SessionError::Convert)?;
        let coarse = CoarseInput::from_verified(verified, &requested_checks)
            .map_err(SessionError::Coarse)?;
        let private_result = verified_private_result(coarse.as_verified(), &self.table)
            .map_err(|_| SessionError::MissingSegment)?;
        let personal_facts =
            summarize_personal_facts(coarse.as_verified(), housing_summary.clone(), gross_summary);
        let flagged = !private_result.failed_checks.is_empty();
        let years_used = coarse.years_used();
        let packed = ZeroizedCoarseInput::pack(&coarse).map_err(SessionError::Token)?;
        scrub_coarse_input(coarse);

        let res = {
            let mut map = self.lock();
            match map.get_live_mut(id, now_after) {
                Ok(entry) if matches!(entry.state, SessionState::Finishing) => {
                    entry.answers = None;
                    entry.state = if flagged {
                        SessionState::AwaitingDisclosure {
                            input: packed,
                            housing: housing_summary,
                            gross: gross_summary,
                        }
                    } else {
                        SessionState::ReadyToMint {
                            input: packed,
                            disclosure: DisclosureChoice::Hold,
                            flagged: false,
                            housing: housing_summary,
                            gross: gross_summary,
                        }
                    };
                    Ok(())
                }
                Ok(_) => Err(SessionError::InvalidState),
                Err(SessionError::NotFound) if now_after >= expires_at => {
                    Err(SessionError::Expired)
                }
                Err(err) => Err(err),
            }
        };
        res?;
        cleanup.disarm();

        Ok(FinishPreview {
            private_result,
            requires_disclosure: flagged,
            years_used,
            partner: Some(partner),
            personal_facts: Some(personal_facts),
        })
    }

    pub fn preview(&self, id: &SessionId) -> Result<FinishPreview, SessionError> {
        let now = self.clock.now();
        let (packed, expected_checks, partner, flagged, housing, gross) = {
            let mut map = self.lock();
            let entry = map.get_live_mut(id, now)?;
            match &entry.state {
                SessionState::ReadyToMint {
                    input,
                    flagged,
                    housing,
                    gross,
                    ..
                } => (
                    ZeroizedCoarseInput {
                        bytes: Zeroizing::new(input.bytes.as_slice().to_vec()),
                        years_used: input.years_used,
                    },
                    entry.spec.level.checks.clone(),
                    entry.spec.partner,
                    *flagged,
                    housing.clone(),
                    *gross,
                ),
                SessionState::AwaitingDisclosure { .. } => {
                    return Err(SessionError::DisclosureRequired);
                }
                _ => return Err(SessionError::InvalidState),
            }
        };
        let coarse = packed
            .unpack(&expected_checks)
            .map_err(SessionError::Token)?;
        let private_result = verified_private_result(coarse.as_verified(), &self.table)
            .map_err(|_| SessionError::MissingSegment)?;
        let personal_facts = summarize_personal_facts(coarse.as_verified(), housing, gross);
        scrub_coarse_input(coarse);
        Ok(FinishPreview {
            private_result,
            requires_disclosure: flagged,
            years_used: packed.years_used,
            partner: Some(partner),
            personal_facts: Some(personal_facts),
        })
    }

    pub fn set_disclosure(
        &self,
        id: &SessionId,
        choice: DisclosureChoice,
    ) -> Result<(), SessionError> {
        let now = self.clock.now();
        let mut map = self.lock();
        let entry = map.get_live_mut(id, now)?;
        let next = match std::mem::replace(&mut entry.state, SessionState::Finishing) {
            SessionState::AwaitingDisclosure {
                input,
                housing,
                gross,
            } => SessionState::ReadyToMint {
                input,
                disclosure: choice,
                flagged: true,
                housing,
                gross,
            },
            SessionState::ReadyToMint {
                input,
                flagged: true,
                housing,
                gross,
                ..
            } => SessionState::ReadyToMint {
                input,
                disclosure: choice,
                flagged: true,
                housing,
                gross,
            },
            SessionState::ReadyToMint {
                input,
                disclosure,
                flagged: false,
                housing,
                gross,
            } => {
                entry.state = SessionState::ReadyToMint {
                    input,
                    disclosure,
                    flagged: false,
                    housing,
                    gross,
                };
                return Err(SessionError::NotFlagged);
            }
            other => {
                entry.state = other;
                return Err(SessionError::InvalidState);
            }
        };
        entry.state = next;
        Ok(())
    }

    pub fn issue_token(
        &self,
        id: &SessionId,
        keys: &EnclaveKeys,
    ) -> Result<(PartnerToken, PartnerHeader), SessionError> {
        let now = self.clock.now();
        let entry = {
            let mut map = self.lock();
            let entry = map.get_live_mut(id, now)?;
            match &entry.state {
                SessionState::ReadyToMint { .. } => {}
                SessionState::AwaitingDisclosure { .. } => {
                    return Err(SessionError::DisclosureRequired);
                }
                _ => return Err(SessionError::InvalidState),
            }
            if now >= entry.spec.room_expires_at {
                map.entries.remove(id);
                return Err(SessionError::RoomExpired);
            }
            map.entries.remove(id).expect("checked present")
        };

        let SessionState::ReadyToMint {
            input, disclosure, ..
        } = entry.state
        else {
            unreachable!("checked ReadyToMint before removing");
        };
        let coarse = input
            .unpack(&entry.spec.level.checks)
            .map_err(SessionError::Token)?;
        let header = PartnerHeader {
            version: TOKEN_VERSION,
            room_id: entry.spec.room_id,
            partner: entry.spec.partner,
            level: entry.spec.level,
            years_used: input.years_used,
            issued_at: now,
            expires_at: entry.spec.room_expires_at,
        };
        let token =
            PartnerToken::seal(keys, &header, &coarse, disclosure).map_err(SessionError::Token)?;
        scrub_coarse_input(coarse);
        drop(input);
        Ok((token, header))
    }

    pub fn evict_expired(&self) -> usize {
        let now = self.clock.now();
        self.lock().evict_expired(now)
    }

    pub fn active_count(&self) -> usize {
        self.lock().entries.len()
    }
}
