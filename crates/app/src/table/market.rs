//! Monthly Korean housing-market, mortgage/jeonse regulation, policy-loan, and budget-allocation
//! registry (`tables/market/current.toml`).
//!
//! Operators can hot-swap `MARKET_PATH` once a month without recompiling or restarting `verify`:
//! `MarketHandle::get()` re-checks the file's modification timestamp at most once every 60 seconds
//! and swaps in the validated snapshot atomically.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

use engine::{LoanQualification, MarriagePlan, PolicyLoanCode};
use serde::{Deserialize, Serialize};
use time::Date;
use time::format_description::well_known::Iso8601;

const EMBEDDED_CURRENT: &str = include_str!("../../../../tables/market/current.toml");
const RELOAD_CHECK_INTERVAL: Duration = Duration::from_secs(60);

const FORBIDDEN_SUBSTRINGS: [&str; 9] = [
    "부부",
    "여성",
    "남성",
    "검증",
    "자산 확인",
    "탈락",
    "연체",
    "카드론",
    "현금서비스",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketSnapshot {
    pub meta: MarketMeta,
    pub regulation: MarketRegulation,
    pub policy_loans: MarketPolicyLoans,
    pub wedding_and_gift: MarketWeddingAndGift,
    pub budget_allocation: MarketBudgetAllocation,
    pub regions: Vec<RegionMarket>,
    #[serde(default)]
    pub starter_tracks: Vec<StarterTrackMarket>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketMeta {
    pub edition: String,
    pub updated_on: String,
    pub next_review_on: String,
    pub cadence_days: u16,
    pub unit_area_label: String,
    pub price_source: String,
    pub policy_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketRegulation {
    pub metro_first_time_ltv_pct: i64,
    pub metro_general_ltv_pct: i64,
    pub mortgage_cap_tier1_price_manwon: i64,
    pub mortgage_cap_tier1_limit_manwon: i64,
    pub mortgage_cap_tier2_price_manwon: i64,
    pub mortgage_cap_tier2_limit_manwon: i64,
    pub mortgage_cap_tier3_limit_manwon: i64,
    pub dsr_cap_pct: i64,
    pub periodic_base_rate_bp: u16,
    pub periodic_stress_add_bp: u16,
    pub periodic_annual_cost_per_eok_won: i64,
    pub variable_stress_add_bp: u16,
    pub variable_annual_cost_per_eok_won: i64,
    pub jeonse_ltv_pct: i64,
    pub commercial_jeonse_max_manwon: i64,
    pub commercial_jeonse_income_mult_permille: i64,
    pub one_home_jeonse_cap_manwon: i64,
    pub buy_closing_low_permille: i64,
    pub buy_closing_mid_permille: i64,
    pub buy_closing_high_permille: i64,
    pub jeonse_closing_permille: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketPolicyLoans {
    pub beotimmok_couple_gross_max_manwon: i64,
    pub beotimmok_solo_gross_max_manwon: i64,
    pub beotimmok_net_asset_cap_manwon: i64,
    pub beotimmok_deposit_cap_manwon: i64,
    pub beotimmok_max_limit_manwon: i64,
    pub beotimmok_rate_min_bp: u16,
    pub beotimmok_rate_max_bp: u16,
    pub beotimmok_solo_surcharge_bp: u16,
    pub didimdol_couple_gross_max_manwon: i64,
    pub didimdol_solo_gross_max_manwon: i64,
    pub didimdol_net_asset_cap_manwon: i64,
    pub didimdol_price_cap_manwon: i64,
    pub didimdol_max_limit_manwon: i64,
    pub didimdol_rate_min_bp: u16,
    pub didimdol_rate_max_bp: u16,
    pub bogeumjari_couple_gross_max_manwon: i64,
    pub bogeumjari_solo_gross_max_manwon: i64,
    pub bogeumjari_price_cap_manwon: i64,
    pub bogeumjari_max_limit_manwon: i64,
    pub bogeumjari_rate_min_bp: u16,
    pub bogeumjari_rate_max_bp: u16,
    pub newborn_dual_gross_max_manwon: i64,
    pub newborn_each_gross_max_manwon: i64,
    pub newborn_buy_price_cap_manwon: i64,
    pub newborn_buy_net_asset_cap_manwon: i64,
    pub newborn_buy_max_limit_manwon: i64,
    pub newborn_buy_rate_min_bp: u16,
    pub newborn_buy_rate_max_bp: u16,
    pub newborn_jeonse_deposit_cap_manwon: i64,
    pub newborn_jeonse_net_asset_cap_manwon: i64,
    pub newborn_jeonse_max_limit_manwon: i64,
    pub newborn_jeonse_rate_min_bp: u16,
    pub newborn_jeonse_rate_max_bp: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketWeddingAndGift {
    pub average_wedding_cost_manwon: i64,
    pub frugal_wedding_cost_manwon: i64,
    pub slider_wedding_min_manwon: i64,
    pub slider_wedding_max_manwon: i64,
    pub slider_wedding_step_manwon: i64,
    pub gift_tax_free_single_manwon: i64,
    pub gift_tax_free_couple_manwon: i64,
    pub slider_gift_max_manwon: i64,
    pub slider_gift_step_manwon: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketBudgetAllocation {
    pub tier1_edge_manwon: i64,
    pub tier2_edge_manwon: i64,
    pub tier3_edge_manwon: i64,
    pub wedding_marginal_pcts: [i64; 4],
    pub wedding_couple_cap_manwon: i64,
    pub wedding_single_cap_manwon: i64,
    pub reserve_marginal_pcts: [i64; 4],
    pub reserve_couple_cap_manwon: i64,
    pub reserve_single_cap_manwon: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionMarket {
    pub id: String,
    pub chip: String,
    pub name: String,
    pub district_hint: String,
    pub jeonse_manwon: i64,
    pub buy_manwon: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarterTrackMarket {
    pub id: String,
    pub name: String,
    pub target_label: String,
    pub deposit_manwon: i64,
    pub min_own_equity_manwon: i64,
    pub net_asset_cap_manwon: i64,
    pub gross_income_cap_manwon: i64,
    pub loan_and_cost_note: String,
    pub safety_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarterTrackDiagnosis {
    pub id: String,
    pub name: String,
    pub target_label: String,
    pub min_own_equity_manwon: i64,
    pub shortfall_manwon: i64,
    pub is_recommended: bool,
    pub badge_label: String,
    pub badge_class: &'static str,
    pub loan_and_cost_note: String,
    pub safety_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarterLadderDiagnosis {
    /// True when none of the 24평 apartment regions can be entered immediately without capital boost.
    pub is_primary_mode: bool,
    /// True when starter/public-rental options should stay expanded by default (housing own capital < 1.2억).
    pub default_open: bool,
    pub recommended_track_name: String,
    pub metro_24py_chip: String,
    pub metro_24py_shortfall_manwon: i64,
    pub metro_24py_months: Option<i64>,
    pub seoul_24py_chip: String,
    pub seoul_24py_shortfall_manwon: i64,
    pub seoul_24py_months: Option<i64>,
    pub tracks: Vec<StarterTrackDiagnosis>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetSplit {
    pub total_manwon: i64,
    pub housing_manwon: i64,
    pub wedding_manwon: i64,
    pub reserve_manwon: i64,
    pub housing_pct: u8,
    pub wedding_pct: u8,
    pub reserve_pct: u8,
    pub svg_housing_w: u16,
    pub svg_wedding_x: u16,
    pub svg_wedding_w: u16,
    pub svg_reserve_x: u16,
    pub svg_reserve_w: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionEntryVerdict {
    /// 매매·전세 모두 현재 가용 자기자본 + 규제 반영 대출 한도 내 진입 가능
    BuyAndJeonseReady,
    /// 매매 사정권 (정책대출 6억↓ 등으로 매매 자기자본 요건 충족)
    BuyReady,
    /// 전세 24평 바로 진입 가능 (매매는 종잣돈 추가 축적 권장)
    JeonseReady,
    /// 전세 보증금 일부 보강 또는 타 권역 우선 진입 권장
    NeedsCapitalBoost,
}

impl RegionEntryVerdict {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::BuyAndJeonseReady => "매매·전세 가능",
            Self::BuyReady => "매매 가능",
            Self::JeonseReady => "전세 가능",
            Self::NeedsCapitalBoost => "종잣돈 보강",
        }
    }

    pub fn badge_class(self) -> &'static str {
        match self {
            Self::BuyAndJeonseReady | Self::BuyReady => "ed-tint-badge ed-badge-green",
            Self::JeonseReady => "ed-tint-badge",
            Self::NeedsCapitalBoost => "chip chip-gray",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoupleMarketContext {
    pub asset_mid_manwon: i64,
    pub housing_own_cap_manwon: i64,
    pub recommended_wedding_manwon: i64,
    pub recommended_reserve_manwon: i64,
    pub combined_gross_mid_manwon: i64,
    pub existing_debt_annual_manwon: i64,
    pub dsr_periodic_mid_manwon: i64,
    pub beotimmok_eligible: bool,
    pub didimdol_eligible: bool,
    pub bogeumjari_eligible: bool,
    pub newborn_eligible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionDiagnosis {
    pub id: String,
    pub chip: String,
    pub name: String,
    pub district_hint: String,
    pub jeonse_manwon: i64,
    pub buy_manwon: i64,
    pub jeonse_closing_manwon: i64,
    pub buy_closing_manwon: i64,
    pub jeonse_loan_cap_manwon: i64,
    pub jeonse_loan_track: &'static str,
    pub jeonse_used_loan_manwon: i64,
    pub jeonse_shortfall_manwon: i64,
    pub jeonse_ready_pct: u8,
    pub jeonse_bar_w: u16,
    pub buy_loan_cap_manwon: i64,
    pub buy_loan_track: &'static str,
    pub buy_used_loan_manwon: i64,
    pub buy_shortfall_manwon: i64,
    pub buy_ready_pct: u8,
    pub buy_bar_w: u16,
    pub newborn_buy_tip: bool,
    pub verdict: RegionEntryVerdict,
}

fn parse_iso_date(s: &str) -> Result<Date, String> {
    if s.len() != 10 {
        return Err(format!("date '{s}' must be YYYY-MM-DD"));
    }
    Date::parse(s, &Iso8601::DATE).map_err(|e| format!("invalid date '{s}': {e}"))
}

fn check_no_forbidden_copy(field: &str, text: &str) -> Result<(), String> {
    for word in FORBIDDEN_SUBSTRINGS {
        if text.contains(word) {
            return Err(format!(
                "market snapshot field '{field}' contains forbidden copy term '{word}'"
            ));
        }
    }
    Ok(())
}

fn round_ten_man(v: i64) -> i64 {
    if v <= 0 { 0 } else { ((v + 5) / 10) * 10 }
}

impl MarketSnapshot {
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED_CURRENT).expect("embedded tables/market/current.toml must be valid")
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let snap: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if snap.meta.edition.trim().is_empty() {
            return Err("meta.edition must not be empty".into());
        }
        let updated = parse_iso_date(&snap.meta.updated_on)?;
        let next_review = parse_iso_date(&snap.meta.next_review_on)?;
        let span_days = (next_review - updated).whole_days();
        if !(20..=40).contains(&span_days) {
            return Err(format!(
                "monthly cadence requires next_review_on ({}) to be 20..=40 days after updated_on ({}), got {span_days} days",
                snap.meta.next_review_on, snap.meta.updated_on
            ));
        }
        if !(20..=40).contains(&snap.meta.cadence_days) {
            return Err("meta.cadence_days must be between 20 and 40 for monthly updates".into());
        }
        for (field, val) in [
            ("meta.edition", snap.meta.edition.as_str()),
            ("meta.unit_area_label", snap.meta.unit_area_label.as_str()),
            ("meta.price_source", snap.meta.price_source.as_str()),
            ("meta.policy_source", snap.meta.policy_source.as_str()),
        ] {
            check_no_forbidden_copy(field, val)?;
        }

        let reg = &snap.regulation;
        if !(40..=85).contains(&reg.metro_first_time_ltv_pct)
            || !(30..=80).contains(&reg.metro_general_ltv_pct)
        {
            return Err("regulation LTV percentages out of realistic bounds".into());
        }
        if reg.mortgage_cap_tier1_price_manwon <= 0
            || reg.mortgage_cap_tier2_price_manwon <= reg.mortgage_cap_tier1_price_manwon
            || reg.mortgage_cap_tier1_limit_manwon < reg.mortgage_cap_tier2_limit_manwon
            || reg.mortgage_cap_tier2_limit_manwon < reg.mortgage_cap_tier3_limit_manwon
            || reg.mortgage_cap_tier3_limit_manwon <= 0
        {
            return Err("regulation mortgage price-tier caps must descend monotonically".into());
        }
        if !(60..=90).contains(&reg.jeonse_ltv_pct) || reg.commercial_jeonse_max_manwon <= 0 {
            return Err("regulation jeonse LTV / max limit invalid".into());
        }

        let ba = &snap.budget_allocation;
        if ba.tier1_edge_manwon <= 0
            || ba.tier2_edge_manwon <= ba.tier1_edge_manwon
            || ba.tier3_edge_manwon <= ba.tier2_edge_manwon
        {
            return Err("budget_allocation tier edges must increase strictly".into());
        }
        for i in 0..4 {
            let w = ba.wedding_marginal_pcts[i];
            let r = ba.reserve_marginal_pcts[i];
            if w < 0 || r < 0 || w + r >= 60 {
                return Err("budget_allocation marginal wedding + reserve must be < 60%".into());
            }
        }

        if snap.regions.len() < 4 {
            return Err("regions must define at least 4 representative zones".into());
        }
        for r in &snap.regions {
            if r.id.trim().is_empty()
                || r.chip.trim().is_empty()
                || r.name.trim().is_empty()
                || r.jeonse_manwon < 10_000
                || r.buy_manwon <= r.jeonse_manwon
            {
                return Err(format!("invalid region entry '{}'", r.id));
            }
            check_no_forbidden_copy(&format!("regions.{}.chip", r.id), &r.chip)?;
            check_no_forbidden_copy(&format!("regions.{}.name", r.id), &r.name)?;
            check_no_forbidden_copy(&format!("regions.{}.district_hint", r.id), &r.district_hint)?;
        }

        if snap.starter_tracks.len() < 3 {
            return Err("starter_tracks must define at least 3 stepping-stone tracks".into());
        }
        for st in &snap.starter_tracks {
            if st.id.trim().is_empty()
                || st.name.trim().is_empty()
                || st.deposit_manwon <= 0
                || st.min_own_equity_manwon < 0
            {
                return Err(format!("invalid starter_track '{}'", st.id));
            }
            for (sub_f, val) in [
                ("name", st.name.as_str()),
                ("target_label", st.target_label.as_str()),
                ("loan_and_cost_note", st.loan_and_cost_note.as_str()),
                ("safety_note", st.safety_note.as_str()),
            ] {
                check_no_forbidden_copy(&format!("starter_tracks.{}.{sub_f}", st.id), val)?;
            }
        }

        Ok(snap)
    }

    pub fn is_review_overdue(&self, today: Date) -> bool {
        parse_iso_date(&self.meta.next_review_on).is_ok_and(|due| today > due)
    }

    pub fn client_json(&self) -> String {
        serde_json::to_string(self).expect("MarketSnapshot serializes to JSON")
    }

    fn progressive_piecewise(&self, capital_manwon: i64, pcts: &[i64; 4], cap_manwon: i64) -> i64 {
        let x = capital_manwon.max(0);
        if x == 0 {
            return 0;
        }
        let ba = &self.budget_allocation;
        let t1 = x.min(ba.tier1_edge_manwon);
        let t2 = (x - ba.tier1_edge_manwon).clamp(0, ba.tier2_edge_manwon - ba.tier1_edge_manwon);
        let t3 = (x - ba.tier2_edge_manwon).clamp(0, ba.tier3_edge_manwon - ba.tier2_edge_manwon);
        let t4 = (x - ba.tier3_edge_manwon).max(0);
        let raw = (t1 * pcts[0] + t2 * pcts[1] + t3 * pcts[2] + t4 * pcts[3] + 50) / 100;
        round_ten_man(raw).min(cap_manwon).min(x / 2)
    }

    pub fn allocate_couple_budget(&self, capital_manwon: i64) -> BudgetSplit {
        self.allocate_with_caps(
            capital_manwon,
            self.budget_allocation.wedding_couple_cap_manwon,
            self.budget_allocation.reserve_couple_cap_manwon,
        )
    }

    pub fn allocate_single_budget(&self, capital_manwon: i64) -> BudgetSplit {
        self.allocate_with_caps(
            capital_manwon,
            self.budget_allocation.wedding_single_cap_manwon,
            self.budget_allocation.reserve_single_cap_manwon,
        )
    }

    fn allocate_with_caps(
        &self,
        capital_manwon: i64,
        wedding_cap_manwon: i64,
        reserve_cap_manwon: i64,
    ) -> BudgetSplit {
        let total = round_ten_man(capital_manwon.max(0));
        if total == 0 {
            return BudgetSplit {
                total_manwon: 0,
                housing_manwon: 0,
                wedding_manwon: 0,
                reserve_manwon: 0,
                housing_pct: 70,
                wedding_pct: 18,
                reserve_pct: 12,
                svg_housing_w: 248,
                svg_wedding_x: 252,
                svg_wedding_w: 62,
                svg_reserve_x: 318,
                svg_reserve_w: 42,
            };
        }
        let wedding = self.progressive_piecewise(
            total,
            &self.budget_allocation.wedding_marginal_pcts,
            wedding_cap_manwon,
        );
        let reserve = self.progressive_piecewise(
            total,
            &self.budget_allocation.reserve_marginal_pcts,
            reserve_cap_manwon,
        );
        let housing = (total - wedding - reserve).max(0);
        let wedding_pct = (((wedding * 100) + total / 2) / total).clamp(2, 35) as u8;
        let reserve_pct = (((reserve * 100) + total / 2) / total).clamp(2, 25) as u8;
        let housing_pct = 100_u8.saturating_sub(wedding_pct + reserve_pct);

        // 360px total width with two 4px gaps (352px active fill).
        let w_w = ((352 * u32::from(wedding_pct)) / 100).clamp(14, 130) as u16;
        let r_w = ((352 * u32::from(reserve_pct)) / 100).clamp(14, 100) as u16;
        let h_w = 352_u16.saturating_sub(w_w + r_w).max(80);
        let w_x = h_w + 4;
        let r_x = w_x + w_w + 4;

        BudgetSplit {
            total_manwon: total,
            housing_manwon: housing,
            wedding_manwon: wedding,
            reserve_manwon: reserve,
            housing_pct,
            wedding_pct,
            reserve_pct,
            svg_housing_w: h_w,
            svg_wedding_x: w_x,
            svg_wedding_w: w_w,
            svg_reserve_x: r_x,
            svg_reserve_w: r_w,
        }
    }

    pub fn buy_closing_cost_manwon(&self, buy_manwon: i64) -> i64 {
        let permille = if buy_manwon <= 60_000 {
            self.regulation.buy_closing_low_permille
        } else if buy_manwon <= 90_000 {
            self.regulation.buy_closing_mid_permille
        } else {
            self.regulation.buy_closing_high_permille
        };
        round_ten_man((buy_manwon.max(0) * permille + 500) / 1_000)
    }

    pub fn jeonse_closing_cost_manwon(&self, jeonse_manwon: i64) -> i64 {
        round_ten_man(
            (jeonse_manwon.max(0) * self.regulation.jeonse_closing_permille + 500) / 1_000,
        )
    }

    pub fn metro_mortgage_price_cap_manwon(&self, buy_manwon: i64) -> i64 {
        let reg = &self.regulation;
        if buy_manwon <= reg.mortgage_cap_tier1_price_manwon {
            reg.mortgage_cap_tier1_limit_manwon
        } else if buy_manwon <= reg.mortgage_cap_tier2_price_manwon {
            reg.mortgage_cap_tier2_limit_manwon
        } else {
            reg.mortgage_cap_tier3_limit_manwon
        }
    }

    pub fn build_couple_context(
        &self,
        plan_opt: Option<&MarriagePlan>,
        asset_mid_manwon: i64,
    ) -> CoupleMarketContext {
        let split = self.allocate_couple_budget(asset_mid_manwon.max(0));
        let Some(p) = plan_opt else {
            return CoupleMarketContext {
                asset_mid_manwon,
                housing_own_cap_manwon: split.housing_manwon,
                recommended_wedding_manwon: split.wedding_manwon,
                recommended_reserve_manwon: split.reserve_manwon,
                combined_gross_mid_manwon: 8_500,
                existing_debt_annual_manwon: 0,
                dsr_periodic_mid_manwon: 35_000,
                beotimmok_eligible: asset_mid_manwon
                    <= self.policy_loans.beotimmok_net_asset_cap_manwon,
                didimdol_eligible: asset_mid_manwon
                    <= self.policy_loans.didimdol_net_asset_cap_manwon,
                bogeumjari_eligible: true,
                newborn_eligible: asset_mid_manwon
                    <= self.policy_loans.newborn_buy_net_asset_cap_manwon,
            };
        };

        let band_mid_man = |b: &engine::MoneyBand, fallback: i64| -> i64 {
            match (b.from(), b.to()) {
                (Some(lo), Some(hi)) => ((lo.0 + hi.0) / 2) / 10_000,
                (Some(lo), None) => (lo.0 / 10_000).saturating_add(4_000),
                (None, Some(hi)) => (hi.0 / 10_000) / 2,
                (None, None) => fallback,
            }
        };

        let gross_mid = band_mid_man(&p.combined_annual_gross, 8_500);
        let debt_monthly_mid = p
            .family
            .monthly_existing_debt
            .as_ref()
            .map_or(0, |b| band_mid_man(b, 0));
        let dsr_periodic_mid = band_mid_man(&p.stress_dsr.periodic_limit, 35_000);

        let is_eligible = |code: PolicyLoanCode| -> bool {
            p.policy_loans.iter().any(|row| {
                row.code == code
                    && matches!(
                        row.qualification,
                        LoanQualification::CoupleEligible
                            | LoanQualification::SoloSpecialEligible
                            | LoanQualification::AssetCapWatch
                    )
            })
        };

        CoupleMarketContext {
            asset_mid_manwon,
            housing_own_cap_manwon: split.housing_manwon,
            recommended_wedding_manwon: split.wedding_manwon,
            recommended_reserve_manwon: split.reserve_manwon,
            combined_gross_mid_manwon: gross_mid,
            existing_debt_annual_manwon: debt_monthly_mid.saturating_mul(12),
            dsr_periodic_mid_manwon: dsr_periodic_mid,
            beotimmok_eligible: is_eligible(PolicyLoanCode::BeotimmokJeonse),
            didimdol_eligible: is_eligible(PolicyLoanCode::DidimdolPurchase),
            bogeumjari_eligible: is_eligible(PolicyLoanCode::BogeumjariPurchase),
            newborn_eligible: is_eligible(PolicyLoanCode::NewbornSpecial),
        }
    }

    pub fn evaluate_region(
        &self,
        reg: &RegionMarket,
        ctx: &CoupleMarketContext,
    ) -> RegionDiagnosis {
        let own_cap = ctx.housing_own_cap_manwon.max(0);
        let j_closing = self.jeonse_closing_cost_manwon(reg.jeonse_manwon);
        let b_closing = self.buy_closing_cost_manwon(reg.buy_manwon);

        // 1. Jeonse loan ceiling: 80% deposit LTV, policy Beotimmok (if deposit <= 7억 & eligible)
        // vs commercial HUG/HF/SGI無주택 (min(4.5억, gross * 3.8 - existing_debt_effect)).
        let j_ltv_cap = (reg.jeonse_manwon * self.regulation.jeonse_ltv_pct) / 100;
        let beotimmok_cap = if ctx.beotimmok_eligible
            && reg.jeonse_manwon <= self.policy_loans.beotimmok_deposit_cap_manwon
        {
            self.policy_loans.beotimmok_max_limit_manwon.min(j_ltv_cap)
        } else {
            0
        };
        let income_j_raw = (ctx.combined_gross_mid_manwon
            * self.regulation.commercial_jeonse_income_mult_permille)
            / 1_000;
        let debt_drag = ctx.existing_debt_annual_manwon.saturating_mul(5);
        let commercial_j_cap = (income_j_raw - debt_drag)
            .max(0)
            .min(self.regulation.commercial_jeonse_max_manwon)
            .min(j_ltv_cap);

        // If deposit <= 7억 and Beotimmok fits the needed gap, prefer low-rate Beotimmok;
        // otherwise use commercial jeonse guarantee if larger.
        let j_net_equity_for_deposit = (own_cap - j_closing).max(0);
        let j_deposit_gap = (reg.jeonse_manwon - j_net_equity_for_deposit).max(0);
        let (jeonse_loan_cap_manwon, jeonse_loan_track) = if beotimmok_cap > 0
            && (j_deposit_gap <= beotimmok_cap || beotimmok_cap >= commercial_j_cap)
        {
            (beotimmok_cap, "신혼 버팀목")
        } else if commercial_j_cap > 0 {
            (commercial_j_cap, "시중 전세대출")
        } else {
            (0, "전세대출 한도 제한")
        };

        let j_total_need = reg.jeonse_manwon + j_closing;
        let jeonse_used_loan_manwon = j_deposit_gap.min(jeonse_loan_cap_manwon);
        let jeonse_shortfall_manwon = (j_total_need - own_cap - jeonse_used_loan_manwon).max(0);
        let jeonse_ready_pct = ((own_cap * 100) / j_total_need.max(1)).clamp(4, 100) as u8;
        let jeonse_bar_w = ((320 * u32::from(jeonse_ready_pct)) / 100) as u16;

        // 2. Purchase loan ceiling: Capital-Metro LTV 70%, price-tier cap (15억↓ 6억 / 15~25억 4억 / 25억↑ 2억),
        // Stress DSR Stage 3 periodic limit, plus policy purchase tracks when buy_manwon <= 6억.
        let b_ltv_cap = (reg.buy_manwon * self.regulation.metro_first_time_ltv_pct) / 100;
        let b_price_tier_cap = self.metro_mortgage_price_cap_manwon(reg.buy_manwon);
        let commercial_b_cap = ctx
            .dsr_periodic_mid_manwon
            .max(0)
            .min(b_ltv_cap)
            .min(b_price_tier_cap);

        let didimdol_cap = if ctx.didimdol_eligible
            && reg.buy_manwon <= self.policy_loans.didimdol_price_cap_manwon
        {
            self.policy_loans.didimdol_max_limit_manwon.min(b_ltv_cap)
        } else {
            0
        };
        let bogeumjari_cap = if ctx.bogeumjari_eligible
            && reg.buy_manwon <= self.policy_loans.bogeumjari_price_cap_manwon
        {
            self.policy_loans.bogeumjari_max_limit_manwon.min(b_ltv_cap)
        } else {
            0
        };

        let b_net_equity_for_price = (own_cap - b_closing).max(0);
        let b_price_gap = (reg.buy_manwon - b_net_equity_for_price).max(0);

        let (buy_loan_cap_manwon, buy_loan_track) = if didimdol_cap > 0
            && (b_price_gap <= didimdol_cap || didimdol_cap >= bogeumjari_cap.max(commercial_b_cap))
        {
            (didimdol_cap, "신혼 디딤돌(6억↓)")
        } else if bogeumjari_cap > 0 && bogeumjari_cap >= commercial_b_cap {
            (bogeumjari_cap, "보금자리론(6억↓)")
        } else if reg.buy_manwon > self.regulation.mortgage_cap_tier1_price_manwon {
            (commercial_b_cap, "주기형 주담대(4억 상한)")
        } else {
            (commercial_b_cap, "주기형 주담대(6억 상한)")
        };

        let b_total_need = reg.buy_manwon + b_closing;
        // Require own_cap >= b_closing (cash must at least cover tax/brokerage/moving) AND cover down payment.
        let buy_used_loan_manwon = if own_cap >= b_closing {
            b_price_gap.min(buy_loan_cap_manwon)
        } else {
            buy_loan_cap_manwon.min(reg.buy_manwon)
        };
        let buy_shortfall_manwon = (b_total_need - own_cap - buy_used_loan_manwon).max(0);
        let buy_ready_pct = ((own_cap * 100) / b_total_need.max(1)).clamp(3, 100) as u8;
        let buy_bar_w = ((320 * u32::from(buy_ready_pct)) / 100) as u16;

        let newborn_buy_tip = ctx.newborn_eligible
            && reg.buy_manwon <= self.policy_loans.newborn_buy_price_cap_manwon
            && reg.buy_manwon > self.policy_loans.didimdol_price_cap_manwon;

        let jeonse_ok = jeonse_shortfall_manwon == 0 && own_cap >= j_closing;
        let buy_ok = buy_shortfall_manwon == 0 && own_cap >= b_closing;
        let verdict = match (buy_ok, jeonse_ok) {
            (true, true) => RegionEntryVerdict::BuyAndJeonseReady,
            (true, false) => RegionEntryVerdict::BuyReady,
            (false, true) => RegionEntryVerdict::JeonseReady,
            (false, false) => RegionEntryVerdict::NeedsCapitalBoost,
        };

        RegionDiagnosis {
            id: reg.id.clone(),
            chip: reg.chip.clone(),
            name: reg.name.clone(),
            district_hint: reg.district_hint.clone(),
            jeonse_manwon: reg.jeonse_manwon,
            buy_manwon: reg.buy_manwon,
            jeonse_closing_manwon: j_closing,
            buy_closing_manwon: b_closing,
            jeonse_loan_cap_manwon,
            jeonse_loan_track,
            jeonse_used_loan_manwon,
            jeonse_shortfall_manwon,
            jeonse_ready_pct,
            jeonse_bar_w,
            buy_loan_cap_manwon,
            buy_loan_track,
            buy_used_loan_manwon,
            buy_shortfall_manwon,
            buy_ready_pct,
            buy_bar_w,
            newborn_buy_tip,
            verdict,
        }
    }

    /// Evaluates all regions in snapshot order and returns `(best_fit_index, rows)`.
    /// Selection priority:
    /// 1. Highest-price region where `BuyAndJeonseReady` or `BuyReady` holds (when couple has purchase equity >= 2.2억),
    /// 2. Otherwise highest-price Seoul/Metro region where `JeonseReady` holds,
    /// 3. Otherwise the most accessible entry region (lowest `jeonse_shortfall_manwon`).
    pub fn evaluate_all_regions(&self, ctx: &CoupleMarketContext) -> (usize, Vec<RegionDiagnosis>) {
        let rows: Vec<RegionDiagnosis> = self
            .regions
            .iter()
            .map(|r| self.evaluate_region(r, ctx))
            .collect();
        if rows.is_empty() {
            return (0, rows);
        }

        let best_buy = (ctx.housing_own_cap_manwon >= 22_000)
            .then(|| {
                rows.iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        matches!(
                            r.verdict,
                            RegionEntryVerdict::BuyAndJeonseReady | RegionEntryVerdict::BuyReady
                        )
                    })
                    .max_by_key(|(_, r)| r.buy_manwon)
                    .map(|(i, _)| i)
            })
            .flatten();

        let best_jeonse = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                matches!(
                    r.verdict,
                    RegionEntryVerdict::BuyAndJeonseReady | RegionEntryVerdict::JeonseReady
                )
            })
            .max_by_key(|(_, r)| r.jeonse_manwon)
            .map(|(i, _)| i);

        let fallback = rows
            .iter()
            .enumerate()
            .min_by_key(|(_, r)| (r.jeonse_shortfall_manwon, r.jeonse_manwon))
            .map_or(0, |(i, _)| i);

        let chosen = best_buy.or(best_jeonse).unwrap_or(fallback);
        (chosen, rows)
    }

    /// Evaluates the 3-tier newlywed starter / public-rental / semi-jeonse stepping-stone ladder
    /// and computes the savings-rate countdown to 24평 apartment entry.
    pub fn evaluate_starter_ladder(
        &self,
        ctx: &CoupleMarketContext,
        region_rows: &[RegionDiagnosis],
        monthly_savings_mid_manwon: i64,
    ) -> StarterLadderDiagnosis {
        let own_cap = ctx.housing_own_cap_manwon.max(0);
        let all_24py_need_boost = region_rows
            .iter()
            .all(|r| r.verdict == RegionEntryVerdict::NeedsCapitalBoost);

        let mut picked_rec = false;
        let mut rec_name = "보증부 월세·반전세 징검다리".to_owned();
        let mut tracks = Vec::with_capacity(self.starter_tracks.len());

        for st in &self.starter_tracks {
            let asset_ok =
                st.net_asset_cap_manwon == 0 || ctx.asset_mid_manwon <= st.net_asset_cap_manwon;
            let income_ok = st.gross_income_cap_manwon == 0
                || ctx.combined_gross_mid_manwon <= st.gross_income_cap_manwon;
            let cap_ok = asset_ok && income_ok;
            let shortfall = (st.min_own_equity_manwon - own_cap).max(0);
            let equity_ok = shortfall == 0;

            let (is_recommended, badge_label, badge_class) = if !cap_ok {
                (false, "소득·자산 상한 초과".to_owned(), "chip chip-gray")
            } else if equity_ok && !picked_rec {
                picked_rec = true;
                rec_name = st.name.clone();
                (
                    true,
                    "1순위 바로 가능".to_owned(),
                    "ed-tint-badge ed-badge-green",
                )
            } else if equity_ok {
                (false, "바로 가능".to_owned(), "ed-tint-badge")
            } else {
                (false, format!("+{}만 보강", shortfall), "chip chip-amber")
            };

            tracks.push(StarterTrackDiagnosis {
                id: st.id.clone(),
                name: st.name.clone(),
                target_label: st.target_label.clone(),
                min_own_equity_manwon: st.min_own_equity_manwon,
                shortfall_manwon: shortfall,
                is_recommended,
                badge_label,
                badge_class,
                loan_and_cost_note: st.loan_and_cost_note.clone(),
                safety_note: st.safety_note.clone(),
            });
        }

        let metro_target = region_rows
            .iter()
            .min_by_key(|r| (r.jeonse_shortfall_manwon, r.jeonse_manwon));
        let seoul_target = region_rows
            .iter()
            .filter(|r| r.id.starts_with("seoul") || r.id == "mapo" || r.id == "gangnam")
            .min_by_key(|r| (r.jeonse_shortfall_manwon, r.jeonse_manwon));

        let months_for = |gap: i64| -> Option<i64> {
            if gap <= 0 {
                Some(0)
            } else if monthly_savings_mid_manwon > 0 {
                Some(((gap + monthly_savings_mid_manwon - 1) / monthly_savings_mid_manwon).min(180))
            } else {
                None
            }
        };

        let (metro_chip, metro_gap) = metro_target
            .map_or(("수도권 역세권(6억↓)".to_owned(), 0), |r| {
                (r.chip.clone(), r.jeonse_shortfall_manwon)
            });
        let (seoul_chip, seoul_gap) = seoul_target
            .map_or(("노원·강서·관악".to_owned(), 0), |r| {
                (r.chip.clone(), r.jeonse_shortfall_manwon)
            });

        StarterLadderDiagnosis {
            is_primary_mode: all_24py_need_boost,
            default_open: all_24py_need_boost || own_cap < 12_000,
            recommended_track_name: rec_name,
            metro_24py_chip: metro_chip,
            metro_24py_shortfall_manwon: metro_gap,
            metro_24py_months: months_for(metro_gap),
            seoul_24py_chip: seoul_chip,
            seoul_24py_shortfall_manwon: seoul_gap,
            seoul_24py_months: months_for(seoul_gap),
            tracks,
        }
    }
}

struct HotMarketState {
    snapshot: Arc<MarketSnapshot>,
    last_checked: Instant,
    last_mtime: Option<SystemTime>,
}

/// Thread-safe monthly market handle supporting live `MARKET_PATH` mtime reload without restart.
#[derive(Clone)]
pub struct MarketHandle {
    path: Option<PathBuf>,
    state: Arc<RwLock<HotMarketState>>,
}

impl MarketHandle {
    pub fn load_or_embedded() -> Self {
        let configured_path = std::env::var("MARKET_PATH")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let (snapshot, mtime) = match configured_path.as_deref() {
            Some(path) => match MarketSnapshot::read(path) {
                Ok(snap) => {
                    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
                    (Arc::new(snap), mtime)
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "failed to load MARKET_PATH; falling back to embedded tables/market/current.toml"
                    );
                    (Arc::new(MarketSnapshot::embedded()), None)
                }
            },
            None => (Arc::new(MarketSnapshot::embedded()), None),
        };

        if let Ok(now_utc) = time::OffsetDateTime::now_utc()
            .to_offset(time::macros::offset!(+9))
            .date()
            .pipe_ok()
            && snapshot.is_review_overdue(now_utc)
        {
            tracing::warn!(
                edition = %snapshot.meta.edition,
                next_review_on = %snapshot.meta.next_review_on,
                "monthly housing market snapshot is past next_review_on; run `verify table market-check` and update tables/market/current.toml"
            );
        }

        Self {
            path: configured_path,
            state: Arc::new(RwLock::new(HotMarketState {
                snapshot,
                last_checked: Instant::now(),
                last_mtime: mtime,
            })),
        }
    }

    pub fn embedded() -> Self {
        Self {
            path: None,
            state: Arc::new(RwLock::new(HotMarketState {
                snapshot: Arc::new(MarketSnapshot::embedded()),
                last_checked: Instant::now(),
                last_mtime: None,
            })),
        }
    }

    pub fn get(&self) -> Arc<MarketSnapshot> {
        let Some(path) = self.path.as_deref() else {
            return self
                .state
                .read()
                .expect("market lock not poisoned")
                .snapshot
                .clone();
        };

        {
            let guard = self.state.read().expect("market lock not poisoned");
            if guard.last_checked.elapsed() < RELOAD_CHECK_INTERVAL {
                return guard.snapshot.clone();
            }
        }

        let mut guard = self.state.write().expect("market lock not poisoned");
        if guard.last_checked.elapsed() < RELOAD_CHECK_INTERVAL {
            return guard.snapshot.clone();
        }
        guard.last_checked = Instant::now();
        let current_mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if current_mtime.is_some() && current_mtime != guard.last_mtime {
            match MarketSnapshot::read(path) {
                Ok(fresh) => {
                    tracing::info!(
                        edition = %fresh.meta.edition,
                        updated_on = %fresh.meta.updated_on,
                        "reloaded monthly housing market snapshot from MARKET_PATH"
                    );
                    guard.snapshot = Arc::new(fresh);
                    guard.last_mtime = current_mtime;
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "ignoring invalid MARKET_PATH reload; retaining previous snapshot"
                    );
                }
            }
        }
        guard.snapshot.clone()
    }
}

trait PipeOk: Sized {
    fn pipe_ok(self) -> Result<Self, ()> {
        Ok(self)
    }
}
impl PipeOk for Date {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_market_snapshot_parses_and_enforces_copy_discipline() {
        let m = MarketSnapshot::embedded();
        assert_eq!(m.meta.edition, "2026.12");
        assert_eq!(m.regions.len(), 6);
        let due = parse_iso_date("2027-01-27").unwrap();
        assert!(!m.is_review_overdue(due));
        assert!(m.is_review_overdue(parse_iso_date("2027-01-28").unwrap()));
    }

    #[test]
    fn progressive_budget_allocation_is_monotone_and_sums_to_total() {
        let m = MarketSnapshot::embedded();
        let mut prev_h = 0;
        let mut prev_w = 0;
        let mut prev_r = 0;
        for cap in (1_000..=250_000).step_by(500) {
            let s = m.allocate_couple_budget(cap);
            assert_eq!(
                s.housing_manwon + s.wedding_manwon + s.reserve_manwon,
                s.total_manwon
            );
            assert_eq!(s.housing_pct + s.wedding_pct + s.reserve_pct, 100);
            assert!(
                s.housing_manwon >= prev_h,
                "housing dropped at {cap}: {} < {prev_h}",
                s.housing_manwon
            );
            assert!(
                s.wedding_manwon >= prev_w,
                "wedding dropped at {cap}: {} < {prev_w}",
                s.wedding_manwon
            );
            assert!(
                s.reserve_manwon >= prev_r,
                "reserve dropped at {cap}: {} < {prev_r}",
                s.reserve_manwon
            );
            assert!(s.wedding_manwon <= m.budget_allocation.wedding_couple_cap_manwon);
            assert!(s.reserve_manwon <= m.budget_allocation.reserve_couple_cap_manwon);
            prev_h = s.housing_manwon;
            prev_w = s.wedding_manwon;
            prev_r = s.reserve_manwon;
        }
    }

    #[test]
    fn mortgage_caps_and_policy_price_ceilings_hold_across_regions() {
        let m = MarketSnapshot::embedded();
        // High-income couple (DSR 9억) with 5억 net assets -> housing equity ~4.03억
        let split = m.allocate_couple_budget(50_000);
        let ctx = CoupleMarketContext {
            asset_mid_manwon: 50_000,
            housing_own_cap_manwon: split.housing_manwon,
            recommended_wedding_manwon: split.wedding_manwon,
            recommended_reserve_manwon: split.reserve_manwon,
            combined_gross_mid_manwon: 14_000,
            existing_debt_annual_manwon: 0,
            dsr_periodic_mid_manwon: 90_000,
            beotimmok_eligible: false,
            didimdol_eligible: false,
            bogeumjari_eligible: false,
            newborn_eligible: true,
        };

        // Gangnam (19.5억 > 15억) must cap mortgage at 4.0억 despite 9억 DSR!
        let gangnam = m.evaluate_region(&m.regions[0], &ctx);
        assert_eq!(gangnam.id, "gangnam");
        assert_eq!(gangnam.buy_loan_cap_manwon, 40_000);
        assert!(gangnam.buy_shortfall_manwon > 100_000);

        // Mapo (14.8억 <= 15억) must cap mortgage at 6.0억!
        let mapo = m.evaluate_region(&m.regions[1], &ctx);
        assert_eq!(mapo.id, "mapo");
        assert_eq!(mapo.buy_loan_cap_manwon, 60_000);
        assert_eq!(mapo.verdict, RegionEntryVerdict::JeonseReady);

        // Seoul Entry (7.6억 <= 9억): LTV 70% = 5.32억 (< 6억 cap), own_cap ~4.03억 -> BuyAndJeonseReady + newborn tip!
        let entry = m.evaluate_region(&m.regions[4], &ctx);
        assert_eq!(entry.id, "seoul_entry");
        assert_eq!(entry.buy_loan_cap_manwon, 53_200);
        assert_eq!(entry.verdict, RegionEntryVerdict::BuyAndJeonseReady);
        assert!(entry.newborn_buy_tip);

        // Metro Station (5.8억 <= 6억): when Bogeumjari is eligible, even low-DSR couple gets 70% LTV up to 4.2억.
        let low_dsr_ctx = CoupleMarketContext {
            dsr_periodic_mid_manwon: 22_000,
            bogeumjari_eligible: true,
            ..ctx
        };
        let metro = m.evaluate_region(&m.regions[5], &low_dsr_ctx);
        assert_eq!(metro.id, "metro_station");
        assert_eq!(metro.buy_loan_track, "보금자리론(6억↓)");
        assert_eq!(metro.buy_loan_cap_manwon, 40_600);
    }

    #[test]
    fn starter_ladder_guides_couples_below_metro_24py_threshold() {
        let m = MarketSnapshot::embedded();
        // 1) 8,000만 net assets -> housing equity ~5,200만 (< 7,210만 needed for 3.5억 24py jeonse)
        let s80 = m.allocate_couple_budget(8_000);
        let ctx80 = CoupleMarketContext {
            asset_mid_manwon: 8_000,
            housing_own_cap_manwon: s80.housing_manwon,
            recommended_wedding_manwon: s80.wedding_manwon,
            recommended_reserve_manwon: s80.reserve_manwon,
            combined_gross_mid_manwon: 7_200,
            existing_debt_annual_manwon: 0,
            dsr_periodic_mid_manwon: 35_000,
            beotimmok_eligible: true,
            didimdol_eligible: true,
            bogeumjari_eligible: true,
            newborn_eligible: true,
        };
        let (_, rows80) = m.evaluate_all_regions(&ctx80);
        let ladder80 = m.evaluate_starter_ladder(&ctx80, &rows80, 300);
        assert!(ladder80.is_primary_mode);
        assert!(ladder80.tracks[0].is_recommended);
        assert_eq!(ladder80.tracks[0].id, "small_safe_jeonse");
        assert_eq!(ladder80.metro_24py_months, Some(9));

        // 2) 3,500만 net assets -> housing equity ~2,280만 -> SH/LH public rental recommended
        let s35 = m.allocate_couple_budget(3_500);
        let ctx35 = CoupleMarketContext {
            asset_mid_manwon: 3_500,
            housing_own_cap_manwon: s35.housing_manwon,
            ..ctx80
        };
        let (_, rows35) = m.evaluate_all_regions(&ctx35);
        let ladder35 = m.evaluate_starter_ladder(&ctx35, &rows35, 250);
        assert!(ladder35.is_primary_mode);
        assert!(ladder35.tracks[1].is_recommended);
        assert_eq!(ladder35.tracks[1].id, "public_newlywed_rental");

        // 3) 0원 / negative net assets -> semi-jeonse stepping stone recommended without rejection
        let ctx0 = CoupleMarketContext {
            asset_mid_manwon: 0,
            housing_own_cap_manwon: 0,
            ..ctx80
        };
        let (_, rows0) = m.evaluate_all_regions(&ctx0);
        let ladder0 = m.evaluate_starter_ladder(&ctx0, &rows0, 200);
        assert!(ladder0.is_primary_mode);
        assert!(ladder0.tracks[2].is_recommended);
        assert_eq!(ladder0.tracks[2].id, "semi_jeonse_stepping_stone");
        assert_eq!(ladder0.metro_24py_months, Some(40));
    }
}
