//! 2026 newlywed housing policy-loan matching ('1인 소득 특례' effective 2026-10-19),
//! Capital-Metro Stress DSR Stage 3 (+3.0%p) commercial mortgage capacity bands, and
//! marriage gift-tax exemption / family-support cashflow diagnostics.
//!
//! All calculations run strictly over coarse per-partner flow bands and net-asset tier bounds
//! using integer `Won` arithmetic (zero floats), preserving `no_inversion` and partner symmetry.

use serde::{Deserialize, Serialize};

use crate::band::{MoneyBand, allowance_value, coarse, coarse_year, other_value};
use crate::report::{ReportError, shared_report, verified_report};
use crate::table::{MissingSegment, PercentileTable, SegmentKey};
use crate::types::{PartnerInput, SharedReport, Tier, VerifiedInput, Won};

const MAN: i64 = 10_000;
const EOK: i64 = 100_000_000;

/// 2026 marriage gift-tax exemption per couple: 1.5억 per partner (5,000만 10-year lineal
/// ascendant base + 1.0억 marriage/childbirth special deduction) = 3.0억 combined tax-free.
pub const MARRIAGE_GIFT_TAX_FREE_SINGLE_WON: i64 = 150_000_000;
pub const MARRIAGE_GIFT_TAX_FREE_COUPLE_WON: i64 = 300_000_000;

/// 2026 policy-loan net-asset ceilings.
pub const BEOTIMMOK_NET_ASSET_CAP_WON: i64 = 345_000_000;
pub const DIDIMDOL_NET_ASSET_CAP_WON: i64 = 511_000_000;

const GROSS_ANNUAL_EDGES: [i64; 9] = [
    4_000 * MAN,
    6_000 * MAN,
    7_500 * MAN,
    8_500 * MAN,
    10_000 * MAN,
    13_000 * MAN,
    16_000 * MAN,
    20_000 * MAN,
    25_000 * MAN,
];

const DSR_LIMIT_EDGES: [i64; 10] = [
    10_000 * MAN,
    20_000 * MAN,
    30_000 * MAN,
    40_000 * MAN,
    50_000 * MAN,
    60_000 * MAN,
    75_000 * MAN,
    90_000 * MAN,
    110_000 * MAN,
    140_000 * MAN,
];

const DSR_BOOST_EDGES: [i64; 5] = [
    2_000 * MAN,
    5_000 * MAN,
    8_000 * MAN,
    12_000 * MAN,
    18_000 * MAN,
];

const FAMILY_SUPPORT_EDGES: [i64; 5] = [0, 30 * MAN, 70 * MAN, 120 * MAN, 200 * MAN];

fn band_on(edges: &[i64], won: i64) -> MoneyBand {
    let k = edges.partition_point(|e| *e <= won);
    let from = k.checked_sub(1).map(|i| Won(edges[i]));
    let to = edges.get(k).copied().map(Won);
    MoneyBand::new(from, to)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyLoanCode {
    /// 신혼전용 버팀목 전세자금대출 (합산 7,500만 / 1인 특례 5,000만, 순자산 3.45억 이하)
    BeotimmokJeonse,
    /// 신혼전용 디딤돌 구입자금대출 (합산 8,500만 / 1인 특례 6,000만, 순자산 5.11억 이하)
    DidimdolPurchase,
    /// 보금자리론 신혼·생애최초 (합산 8,500만 / 1인 특례 7,000만, 순자산 상한 없음)
    BogeumjariPurchase,
    /// 신생아 특례 디딤돌·버팀목 (2년 내 출산 연계, 맞벌이 2.0억 & 각자 1.3억 이하)
    NewbornSpecial,
    /// 시중은행 주택담보대출 (스트레스 DSR 3단계 주기형/혼합형 최적화)
    CommercialStressDsr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoanQualification {
    /// 합산 소득과 순자산 구간 모두 적격
    CoupleEligible,
    /// 합산 소득은 초과하나 2026.10.19 시행 '1인 소득 특례'(단독 차주 신청)로 적격
    SoloSpecialEligible,
    /// 소득 요건은 충족하나 순자산 구간이 상한선(3.45억/5.11억)과 겹쳐 심사 전 확인 필요
    AssetCapWatch,
    /// 소득 또는 순자산 구간이 상한을 초과하여 타 상품 전환 권장
    ExceedsCap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetCapStatus {
    /// 현재 구간 전체가 정책대출 순자산 상한 이내
    WithinCap,
    /// 현재 구간이 순자산 상한 경계를 포함 (양가 지원금 유입 시점 주의)
    NearCapBoundary,
    /// 현재 구간 하한이 순자산 상한을 초과
    AboveCap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyLoanTrack {
    pub code: PolicyLoanCode,
    pub qualification: LoanQualification,
    pub max_limit_won: Won,
    pub rate_min_bp: u16,
    pub rate_max_bp: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StressDsrSummary {
    /// 수도권 5년 주기형(+1.2%p 스트레스 가산, 심사금리 약 5.4%) 30년 만기 한도 구간
    pub periodic_limit: MoneyBand,
    /// 수도권 변동형(+3.0%p 스트레스 3단계 가산, 심사금리 약 7.2%) 30년 만기 한도 구간
    pub variable_limit: MoneyBand,
    /// 기존 대출·정기 상환액 선상환 시 늘어나는 주담대 한도 순증 구간
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debt_payoff_boost: Option<MoneyBand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilyCashflowSummary {
    /// 두 사람 합산 월 고정 가족 지원비 구간
    pub monthly_family_support: MoneyBand,
    /// 외벌이(1인 휴직) 전환 또는 금리 +1%p 상승 시에도 월 기초 현금흐름 방어가 가능한지 여부
    pub single_earner_buffer_ok: bool,
    /// 양가 합산 혼인·출산 증여재산공제 비과세 한도 (최대 3.0억 원)
    pub gift_tax_free_couple_won: Won,
    /// 버팀목 전세 순자산 상한(3.45억) 대비 현재 순자산 구간 여유 상태
    pub beotimmok_asset_status: AssetCapStatus,
    /// 디딤돌 구입 순자산 상한(5.11억) 대비 현재 순자산 구간 여유 상태
    pub didimdol_asset_status: AssetCapStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarriagePlan {
    /// 두 사람 합산 추정 세전 연소득 구간
    pub combined_annual_gross: MoneyBand,
    /// 합산 소득 상한 초과에도 2026.10 '1인 소득 특례'가 작동해 정책대출이 열리는지 여부
    pub solo_special_unlocked: bool,
    /// 현재 소득·순자산 구간에서 가장 유리한 1순위 주거 조달 트랙
    pub recommended_track: PolicyLoanCode,
    /// 2026 주요 신혼 정책대출 4종 적격 판정
    pub policy_loans: Vec<PolicyLoanTrack>,
    /// 수도권 스트레스 DSR 3단계 시중은행 주담대 한도 시뮬레이션
    pub stress_dsr: StressDsrSummary,
    /// 가족 지원비·증여세 비과세·순자산 상한 충돌 진단
    pub family: FamilyCashflowSummary,
}

/// Converts a coarse monthly take-home midpoint into an estimated annual pre-tax gross income
/// using 2026 Korean wage tax + 4-major-insurance effective deduction brackets (integer math).
fn estimate_annual_gross_from_monthly_take_home(monthly_th: i64) -> i64 {
    let annual_th = monthly_th.max(0).saturating_mul(12);
    let mult_pct = if monthly_th < 350 * MAN {
        114
    } else if monthly_th < 550 * MAN {
        118
    } else if monthly_th < 850 * MAN {
        123
    } else {
        128
    };
    annual_th.saturating_mul(mult_pct) / 100
}

fn check_asset_cap(bounds: (Option<Won>, Option<Won>), cap_won: i64) -> AssetCapStatus {
    let lo = bounds.0.map_or(0, |w| w.0);
    if lo > cap_won {
        return AssetCapStatus::AboveCap;
    }
    match bounds.1 {
        Some(hi) if hi.0 <= cap_won => AssetCapStatus::WithinCap,
        _ => AssetCapStatus::NearCapBoundary,
    }
}

fn qualify_with_asset(
    couple_income_ok: bool,
    solo_special_ok: bool,
    asset_status: Option<AssetCapStatus>,
) -> LoanQualification {
    if !couple_income_ok && !solo_special_ok {
        return LoanQualification::ExceedsCap;
    }
    match asset_status {
        Some(AssetCapStatus::AboveCap) => LoanQualification::ExceedsCap,
        Some(AssetCapStatus::NearCapBoundary) => LoanQualification::AssetCapWatch,
        Some(AssetCapStatus::WithinCap) | None => {
            if couple_income_ok {
                LoanQualification::CoupleEligible
            } else {
                LoanQualification::SoloSpecialEligible
            }
        }
    }
}

/// Integer 30-year level-payment principal capacity from annual debt service capacity.
/// At 5.40% (periodic Stress DSR: 4.2% base + 1.2%p), annual payment per 1억 principal is ~6,738,000 won.
/// At 7.20% (variable Stress DSR Stage 3: 4.2% base + 3.0%p), annual payment per 1억 is ~8,145,000 won.
fn principal_from_annual_dsr(annual_dsr_capacity_won: i64, annual_cost_per_eok: i64) -> i64 {
    if annual_dsr_capacity_won <= 0 || annual_cost_per_eok <= 0 {
        return 0;
    }
    let raw =
        (i128::from(annual_dsr_capacity_won) * i128::from(EOK)) / i128::from(annual_cost_per_eok);
    raw.clamp(0, i128::from(30 * EOK)) as i64
}

struct CoarsePlanInputs {
    lower_monthly_th: i64,
    higher_monthly_th: i64,
    combined_monthly_savings: i64,
    combined_monthly_outflow_ex_family: i64,
    combined_monthly_family_support: i64,
    combined_monthly_existing_debt: i64,
    tier_bounds: (Option<Won>, Option<Won>),
}

fn compute_plan(inp: CoarsePlanInputs) -> MarriagePlan {
    let lower_gross = estimate_annual_gross_from_monthly_take_home(inp.lower_monthly_th);
    let higher_gross = estimate_annual_gross_from_monthly_take_home(inp.higher_monthly_th);
    let combined_gross = lower_gross.saturating_add(higher_gross);

    let beotimmok_asset = check_asset_cap(inp.tier_bounds, BEOTIMMOK_NET_ASSET_CAP_WON);
    let didimdol_asset = check_asset_cap(inp.tier_bounds, DIDIMDOL_NET_ASSET_CAP_WON);

    let beotimmok_q = qualify_with_asset(
        combined_gross <= 7_500 * MAN,
        lower_gross <= 5_000 * MAN,
        Some(beotimmok_asset),
    );
    let didimdol_q = qualify_with_asset(
        combined_gross <= 8_500 * MAN,
        lower_gross <= 6_000 * MAN,
        Some(didimdol_asset),
    );
    let bogeumjari_q = qualify_with_asset(
        combined_gross <= 8_500 * MAN,
        lower_gross <= 7_000 * MAN,
        None,
    );
    let dual_earner = inp.lower_monthly_th >= 150 * MAN;
    let newborn_income_ok = if dual_earner {
        combined_gross <= 20_000 * MAN && higher_gross <= 13_000 * MAN
    } else {
        combined_gross <= 13_000 * MAN
    };
    let newborn_q = qualify_with_asset(newborn_income_ok, false, Some(didimdol_asset));

    let solo_special_unlocked =
        [beotimmok_q, didimdol_q, bogeumjari_q].contains(&LoanQualification::SoloSpecialEligible);

    let beotimmok_surcharge = if beotimmok_q == LoanQualification::SoloSpecialEligible {
        30
    } else {
        0
    };

    let policy_loans = vec![
        PolicyLoanTrack {
            code: PolicyLoanCode::BeotimmokJeonse,
            qualification: beotimmok_q,
            max_limit_won: Won(250_000_000),
            rate_min_bp: 190 + beotimmok_surcharge,
            rate_max_bp: 330 + beotimmok_surcharge,
        },
        PolicyLoanTrack {
            code: PolicyLoanCode::DidimdolPurchase,
            qualification: didimdol_q,
            max_limit_won: Won(320_000_000),
            rate_min_bp: 255,
            rate_max_bp: 385,
        },
        PolicyLoanTrack {
            code: PolicyLoanCode::BogeumjariPurchase,
            qualification: bogeumjari_q,
            max_limit_won: Won(420_000_000),
            rate_min_bp: 490,
            rate_max_bp: 520,
        },
        PolicyLoanTrack {
            code: PolicyLoanCode::NewbornSpecial,
            qualification: newborn_q,
            max_limit_won: Won(400_000_000),
            rate_min_bp: 180,
            rate_max_bp: 450,
        },
    ];

    let is_usable = |q: LoanQualification| {
        matches!(
            q,
            LoanQualification::CoupleEligible
                | LoanQualification::SoloSpecialEligible
                | LoanQualification::AssetCapWatch
        )
    };
    let recommended_track = if matches!(
        didimdol_q,
        LoanQualification::CoupleEligible | LoanQualification::SoloSpecialEligible
    ) {
        PolicyLoanCode::DidimdolPurchase
    } else if matches!(
        beotimmok_q,
        LoanQualification::CoupleEligible | LoanQualification::SoloSpecialEligible
    ) {
        PolicyLoanCode::BeotimmokJeonse
    } else if is_usable(bogeumjari_q) {
        PolicyLoanCode::BogeumjariPurchase
    } else if is_usable(newborn_q) {
        PolicyLoanCode::NewbornSpecial
    } else {
        PolicyLoanCode::CommercialStressDsr
    };

    // Capital Metro Stress DSR Stage 3 (40% bank DSR cap).
    let gross_dsr_40 = combined_gross.saturating_mul(40) / 100;
    let existing_annual_debt = inp.combined_monthly_existing_debt.saturating_mul(12);
    let net_dsr_capacity = (gross_dsr_40 - existing_annual_debt).max(0);

    let periodic_principal = principal_from_annual_dsr(net_dsr_capacity, 6_738_000);
    let variable_principal = principal_from_annual_dsr(net_dsr_capacity, 8_145_000);
    let debt_payoff_boost = if existing_annual_debt > 0 {
        let boost = principal_from_annual_dsr(existing_annual_debt, 6_738_000);
        (boost >= 2_000 * MAN).then(|| band_on(&DSR_BOOST_EDGES, boost))
    } else {
        None
    };

    let single_earner_surplus = inp.higher_monthly_th
        - inp.combined_monthly_outflow_ex_family
        - inp.combined_monthly_family_support;
    let single_earner_buffer_ok =
        single_earner_surplus >= 0 && inp.combined_monthly_savings >= 100 * MAN;

    MarriagePlan {
        combined_annual_gross: band_on(&GROSS_ANNUAL_EDGES, combined_gross),
        solo_special_unlocked,
        recommended_track,
        policy_loans,
        stress_dsr: StressDsrSummary {
            periodic_limit: band_on(&DSR_LIMIT_EDGES, periodic_principal),
            variable_limit: band_on(&DSR_LIMIT_EDGES, variable_principal),
            debt_payoff_boost,
        },
        family: FamilyCashflowSummary {
            monthly_family_support: band_on(
                &FAMILY_SUPPORT_EDGES,
                inp.combined_monthly_family_support,
            ),
            single_earner_buffer_ok,
            gift_tax_free_couple_won: Won(MARRIAGE_GIFT_TAX_FREE_COUPLE_WON),
            beotimmok_asset_status: beotimmok_asset,
            didimdol_asset_status: didimdol_asset,
        },
    }
}

fn tier_bounds_for_segment(
    table: &PercentileTable,
    segment: SegmentKey,
    tier: Tier,
) -> Result<(Option<Won>, Option<Won>), MissingSegment> {
    let age_from = match segment {
        SegmentKey::Couple {
            householder_age_from,
            ..
        } => householder_age_from,
        SegmentKey::Single { age_from, .. } => age_from,
    };
    let birth_year_val = i64::from(table.survey_year()) - i64::from(age_from);
    let by = crate::types::BirthYear::new(birth_year_val.clamp(1900, 2100))
        .expect("clamped birth year is valid");
    table.tier_bounds(by, by, tier)
}

/// Computes the symmetric 2026 marriage & housing plan for a self-typed couple using only coarse
/// bands and tier bounds (preserving `no_inversion`).
pub fn self_typed_marriage_plan(
    a: &PartnerInput,
    b: &PartnerInput,
    table: &PercentileTable,
) -> Result<MarriagePlan, MissingSegment> {
    let shared = shared_report(a, b, table)?;
    let tier_bounds = table.tier_bounds(a.birth_year, b.birth_year, shared.tier)?;
    let (ca, cb) = (coarse(a), coarse(b));
    let (lower_monthly_th, higher_monthly_th) = if ca.take_home <= cb.take_home {
        (ca.take_home, cb.take_home)
    } else {
        (cb.take_home, ca.take_home)
    };
    let fam = allowance_value(a.allowance_to_parents) + allowance_value(b.allowance_to_parents);
    let debt = other_value(a.other_transfers) + other_value(b.other_transfers);
    let total_outflow = ca.outflow + cb.outflow + ca.rent.max(cb.rent);
    let savings = ca.take_home + cb.take_home - total_outflow;
    Ok(compute_plan(CoarsePlanInputs {
        lower_monthly_th,
        higher_monthly_th,
        combined_monthly_savings: savings,
        combined_monthly_outflow_ex_family: (total_outflow - fam).max(0),
        combined_monthly_family_support: fam,
        combined_monthly_existing_debt: debt,
        tier_bounds,
    }))
}

/// Computes the symmetric 2026 marriage & housing plan for a verified couple inside the enclave.
/// Uses each partner's coarse 3-year mean take-home and spending plus tier bounds so `no_inversion`
/// holds across every year and net-asset sweep while accurately unlocking 2026 '1인 소득 특례'.
pub fn verified_marriage_plan(
    a: &VerifiedInput,
    b: &VerifiedInput,
    table: &PercentileTable,
) -> Result<MarriagePlan, ReportError> {
    let shared = verified_report(a, b, table)?;
    let tier_bounds = table.tier_bounds(a.birth_year, b.birth_year, shared.tier)?;

    let mean_partner = |p: &VerifiedInput| -> (i64, i64, i64) {
        let slice = p.years.as_slice();
        let n = (slice.len() as i64).max(1);
        let mut sum_th = 0i64;
        let mut sum_out = 0i64;
        let mut sum_rent = 0i64;
        for y in slice {
            let cy = coarse_year(p, y);
            sum_th += cy.take_home;
            sum_out += cy.outflow;
            sum_rent += cy.rent;
        }
        (sum_th / n, sum_out / n, sum_rent / n)
    };

    let (tha, outa, renta) = mean_partner(a);
    let (thb, outb, rentb) = mean_partner(b);
    let (lower_monthly_th, higher_monthly_th) = if tha <= thb { (tha, thb) } else { (thb, tha) };
    let fam = allowance_value(a.allowance_to_parents) + allowance_value(b.allowance_to_parents);
    let debt = other_value(a.other_transfers) + other_value(b.other_transfers);
    let total_outflow = outa + outb + renta.max(rentb);
    let savings = tha + thb - total_outflow;

    Ok(compute_plan(CoarsePlanInputs {
        lower_monthly_th,
        higher_monthly_th,
        combined_monthly_savings: savings,
        combined_monthly_outflow_ex_family: (total_outflow - fam).max(0),
        combined_monthly_family_support: fam,
        combined_monthly_existing_debt: debt,
        tier_bounds,
    }))
}

/// Fallback plan builder from an already-stored `SharedReport` (when individual sealed inputs
/// have already been wiped from storage).
pub fn marriage_plan_from_report(
    report: &SharedReport,
    table: &PercentileTable,
) -> Result<MarriagePlan, MissingSegment> {
    let tier_bounds = tier_bounds_for_segment(table, report.segment, report.tier)?;
    let sav_band = report
        .three_year
        .as_ref()
        .map_or(&report.estimated_monthly_savings, |ty| &ty.average_savings);
    let sav_mid = match (sav_band.from().map(|w| w.0), sav_band.to().map(|w| w.0)) {
        (Some(f), Some(t)) => ((f + t) / 2).max(0),
        (Some(f), None) => (f + 150 * MAN).max(0),
        (None, Some(t)) => (t / 2).max(0),
        (None, None) => 200 * MAN,
    };
    let rate_mid_pct = match (
        report.estimated_savings_rate.from_percent(),
        report.estimated_savings_rate.to_percent(),
    ) {
        (Some(f), Some(t)) => ((f + t) / 2).clamp(10, 75),
        (Some(f), None) => (f + 8).clamp(15, 75),
        (None, Some(t)) => (t / 2).clamp(10, 50),
        (None, None) => 35,
    };
    let est_combined_th = if sav_mid > 0 {
        (sav_mid.saturating_mul(100) / rate_mid_pct).max(350 * MAN)
    } else {
        500 * MAN
    };
    // Conservative 45:55 dual-earner split when only combined bands remain.
    let lower_th = est_combined_th.saturating_mul(45) / 100;
    let higher_th = est_combined_th - lower_th;
    let outflow = (est_combined_th - sav_mid).max(150 * MAN);

    Ok(compute_plan(CoarsePlanInputs {
        lower_monthly_th: lower_th,
        higher_monthly_th: higher_th,
        combined_monthly_savings: sav_mid,
        combined_monthly_outflow_ex_family: outflow,
        combined_monthly_family_support: 0,
        combined_monthly_existing_debt: 0,
        tier_bounds,
    }))
}

/// Pure integer gift-tax estimator for a single partner's lineal-ascendant wedding support
/// (`gift_won`), applying the 1.5억 marriage exemption (`5,000만` base + `1.0억` marriage special)
/// minus any prior 10-year gifts (`prior_10y_gift_won`), with 2026 Korean progressive gift-tax
/// brackets and the 3% timely-filing credit.
pub fn estimate_marriage_gift_tax_single(gift_won: i64, prior_10y_gift_won: i64) -> Won {
    let prior = prior_10y_gift_won.max(0);
    let remaining_exemption = (MARRIAGE_GIFT_TAX_FREE_SINGLE_WON - prior).max(0);
    let taxable = (gift_won.max(0) - remaining_exemption).max(0);
    if taxable == 0 {
        return Won(0);
    }
    let gross_tax = if taxable <= EOK {
        taxable * 10 / 100
    } else if taxable <= 5 * EOK {
        (taxable * 20 / 100) - 1_000 * MAN
    } else if taxable <= 10 * EOK {
        (taxable * 30 / 100) - 6_000 * MAN
    } else if taxable <= 30 * EOK {
        (taxable * 40 / 100) - 16_000 * MAN
    } else {
        (taxable * 50 / 100) - 46_000 * MAN
    };
    // 3% timely filing deduction (신고세액공제 3%).
    Won((gross_tax.saturating_mul(97)) / 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_special_unlocks_when_combined_exceeds_but_one_partner_fits() {
        // Partner 1: monthly take-home ~350만 (gross ~4,956만 <= 5,000만)
        // Partner 2: monthly take-home ~650만 (gross ~9,594만)
        // Combined gross ~1.45억 (> 8,500만), net assets within 3.0억 -> SoloSpecialEligible!
        let plan = compute_plan(CoarsePlanInputs {
            lower_monthly_th: 350 * MAN,
            higher_monthly_th: 650 * MAN,
            combined_monthly_savings: 450 * MAN,
            combined_monthly_outflow_ex_family: 500 * MAN,
            combined_monthly_family_support: 50 * MAN,
            combined_monthly_existing_debt: 50 * MAN,
            tier_bounds: (Some(Won(100_000_000)), Some(Won(300_000_000))),
        });
        assert!(plan.solo_special_unlocked);
        let beotimmok = plan
            .policy_loans
            .iter()
            .find(|p| p.code == PolicyLoanCode::BeotimmokJeonse)
            .unwrap();
        let didimdol = plan
            .policy_loans
            .iter()
            .find(|p| p.code == PolicyLoanCode::DidimdolPurchase)
            .unwrap();
        assert_eq!(
            beotimmok.qualification,
            LoanQualification::SoloSpecialEligible
        );
        assert_eq!(beotimmok.rate_min_bp, 220); // +0.3%p solo surcharge applied
        assert_eq!(
            didimdol.qualification,
            LoanQualification::SoloSpecialEligible
        );
        assert!(plan.stress_dsr.debt_payoff_boost.is_some());
    }

    #[test]
    fn marriage_gift_tax_is_zero_up_to_150m_per_partner() {
        assert_eq!(estimate_marriage_gift_tax_single(150_000_000, 0), Won(0));
        // 2.0억 gift with 0 prior -> 5,000만 taxable -> 10% = 500만 -> 97% = 485만
        assert_eq!(
            estimate_marriage_gift_tax_single(200_000_000, 0),
            Won(4_850_000)
        );
    }
}
