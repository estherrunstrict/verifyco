//! Grounded national household, single-person, and newlywed benchmark registry.
//!
//! Operators can point `BENCHMARK_PATH` at a newer `tables/benchmarks/<year>.toml` without
//! recompiling, or rely on the embedded `tables/benchmarks/2026.toml` default.

use std::path::Path;

use serde::Deserialize;

const EMBEDDED_2026: &str = include_str!("../../../../tables/benchmarks/2026.toml");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NationalBenchmarks {
    pub meta: BenchmarkMeta,
    pub all_households: AllHouseholdsBenchmark,
    pub cashflow: CashflowBenchmark,
    pub single_household: SingleHouseholdBenchmark,
    pub newlywed: NewlywedBenchmark,
    #[serde(default = "WagePercentilesBenchmark::default_2026")]
    pub wage_percentiles: WagePercentilesBenchmark,
    pub age_segments: Vec<AgeSegmentBenchmark>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WagePercentilesBenchmark {
    pub producer: String,
    pub survey: String,
    pub compiled_on: String,
    pub url: String,
    pub full_year_p90_manwon: i64,
    pub full_year_p80_manwon: i64,
    pub full_year_p70_manwon: i64,
    pub full_year_p60_manwon: i64,
    pub full_year_median_manwon: i64,
    pub full_year_p40_manwon: i64,
    pub full_year_p30_manwon: i64,
    pub full_year_p20_manwon: i64,
    pub full_year_p10_manwon: i64,
    pub all_workers_p90_manwon: i64,
    pub all_workers_p80_manwon: i64,
    pub all_workers_p70_manwon: i64,
    pub all_workers_median_manwon: i64,
    pub all_workers_p30_manwon: i64,
    pub all_workers_p10_manwon: i64,
    pub self_employed_net_assets_mean_manwon: i64,
    pub wage_earner_net_assets_mean_manwon: i64,
}

impl WagePercentilesBenchmark {
    pub fn default_2026() -> Self {
        Self {
            producer: "국세청 국세통계포털(TASIS)".to_owned(),
            survey: "2024년 귀속 근로소득 천분위".to_owned(),
            compiled_on: "2026-02-24".to_owned(),
            url: "https://tasis.nts.go.kr/".to_owned(),
            full_year_p90_manwon: 10319,
            full_year_p80_manwon: 7850,
            full_year_p70_manwon: 6395,
            full_year_p60_manwon: 5380,
            full_year_median_manwon: 4608,
            full_year_p40_manwon: 3920,
            full_year_p30_manwon: 3360,
            full_year_p20_manwon: 2880,
            full_year_p10_manwon: 2473,
            all_workers_p90_manwon: 8920,
            all_workers_p80_manwon: 6350,
            all_workers_p70_manwon: 5005,
            all_workers_median_manwon: 3420,
            all_workers_p30_manwon: 2050,
            all_workers_p10_manwon: 780,
            self_employed_net_assets_mean_manwon: 62713,
            wage_earner_net_assets_mean_manwon: 52954,
        }
    }

    pub fn full_year_top_percent(&self, annual_gross_manwon: i64) -> u8 {
        let cuts = [
            (self.full_year_p90_manwon, 10),
            (self.full_year_p80_manwon, 20),
            (self.full_year_p70_manwon, 30),
            (self.full_year_p60_manwon, 40),
            (self.full_year_median_manwon, 50),
            (self.full_year_p40_manwon, 60),
            (self.full_year_p30_manwon, 70),
            (self.full_year_p20_manwon, 80),
            (self.full_year_p10_manwon, 90),
        ];
        for (c, top) in cuts {
            if annual_gross_manwon >= c {
                return top;
            }
        }
        95
    }

    pub fn all_workers_top_percent(&self, annual_gross_manwon: i64) -> u8 {
        let cuts = [
            (self.all_workers_p90_manwon, 10),
            (self.all_workers_p80_manwon, 20),
            (self.all_workers_p70_manwon, 30),
            (self.all_workers_median_manwon, 50),
            (self.all_workers_p30_manwon, 70),
            (self.all_workers_p10_manwon, 90),
        ];
        for (c, top) in cuts {
            if annual_gross_manwon >= c {
                return top;
            }
        }
        95
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkMeta {
    pub edition: String,
    pub compiled_on: String,
    pub read_on: String,
    pub primary_producer: String,
    pub primary_survey: String,
    pub newlywed_survey: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllHouseholdsBenchmark {
    pub net_assets_median_manwon: i64,
    pub net_assets_mean_manwon: i64,
    pub net_assets_p90_manwon: i64,
    pub top10_share_permille: i64,
    pub annual_income_mean_manwon: i64,
    pub annual_disposable_mean_manwon: i64,
    pub monthly_disposable_mean_manwon: i64,
    pub table_id: String,
    pub url: String,
    pub compiled_on: String,
    pub read_on: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CashflowBenchmark {
    pub national_surplus_rate_permille: i64,
    pub high_savings_rate_permille: i64,
    pub national_monthly_surplus_manwon: i64,
    pub single_monthly_disposable_mean_manwon: i64,
    pub single_monthly_spend_mean_manwon: i64,
    pub table_id: String,
    pub url: String,
    pub compiled_on: String,
    pub read_on: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SingleHouseholdBenchmark {
    pub net_assets_p25_manwon: i64,
    pub net_assets_median_manwon: i64,
    pub net_assets_mean_manwon: i64,
    pub net_assets_p75_manwon: i64,
    pub net_assets_p90_manwon: i64,
    pub financial_asset_share_permille: i64,
    pub real_asset_share_permille: i64,
    pub financial_asset_mean_manwon: i64,
    pub real_asset_mean_manwon: i64,
    pub table_id: String,
    pub url: String,
    pub compiled_on: String,
    pub read_on: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewlywedBenchmark {
    pub annual_income_mean_manwon: i64,
    pub income_over_1eok_share_permille: i64,
    pub dual_earner_share_permille: i64,
    pub home_ownership_share_permille: i64,
    pub loan_holder_share_permille: i64,
    pub loan_median_manwon: i64,
    pub est_monthly_savings_mean_manwon: i64,
    pub table_id: String,
    pub url: String,
    pub compiled_on: String,
    pub read_on: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgeSegmentBenchmark {
    pub label: String,
    pub age_from: u8,
    pub age_to: u8,
    pub median_manwon: i64,
    pub mean_manwon: i64,
    pub table_id: String,
    pub url: String,
}

fn is_iso_date(s: &str) -> bool {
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

fn check_kosis_link(name: &str, table_id: &str, url: &str) -> Result<(), String> {
    if table_id.trim().is_empty() || !url.starts_with("https://") {
        return Err(format!("{name}: table_id is empty or url is not https"));
    }
    if !url.contains(table_id) {
        return Err(format!(
            "{name}: url {url} does not reference table_id {table_id}"
        ));
    }
    Ok(())
}

impl NationalBenchmarks {
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED_2026).expect("embedded tables/benchmarks/2026.toml must be valid")
    }

    pub fn load_or_embedded() -> Self {
        match std::env::var("BENCHMARK_PATH") {
            Ok(raw) if !raw.trim().is_empty() => {
                Self::read(Path::new(raw.trim())).unwrap_or_else(|err| {
                    tracing::warn!(error = %err, "failed to load BENCHMARK_PATH; falling back to embedded benchmarks");
                    Self::embedded()
                })
            }
            _ => Self::embedded(),
        }
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let b: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if b.meta.edition.trim().is_empty()
            || !is_iso_date(&b.meta.compiled_on)
            || !is_iso_date(&b.meta.read_on)
        {
            return Err("meta requires edition and YYYY-MM-DD dates".into());
        }
        check_kosis_link(
            "all_households",
            &b.all_households.table_id,
            &b.all_households.url,
        )?;
        check_kosis_link("cashflow", &b.cashflow.table_id, &b.cashflow.url)?;
        check_kosis_link(
            "single_household",
            &b.single_household.table_id,
            &b.single_household.url,
        )?;
        check_kosis_link("newlywed", &b.newlywed.table_id, &b.newlywed.url)?;
        if b.single_household.financial_asset_share_permille
            + b.single_household.real_asset_share_permille
            != 1000
        {
            return Err("single_household asset shares must sum to 1000 permille".into());
        }
        if b.age_segments.is_empty() {
            return Err("age_segments must not be empty".into());
        }
        for seg in &b.age_segments {
            if seg.age_from > seg.age_to || seg.median_manwon <= 0 || seg.mean_manwon <= 0 {
                return Err(format!("invalid age_segment {}", seg.label));
            }
            check_kosis_link(&seg.label, &seg.table_id, &seg.url)?;
        }
        Ok(b)
    }

    pub fn age_segment_for(&self, age_from: u8, age_to: u8) -> Option<&AgeSegmentBenchmark> {
        self.age_segments
            .iter()
            .find(|s| s.age_from <= age_from && age_to <= s.age_to)
            .or_else(|| {
                self.age_segments
                    .iter()
                    .find(|s| s.age_from <= age_to && age_from <= s.age_to)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_2026_benchmarks_parse_and_avoid_banned_report_terms() {
        let b = NationalBenchmarks::embedded();
        assert_eq!(b.meta.edition, "2026.12");
        assert_eq!(b.all_households.net_assets_median_manwon, 24256);
        assert_eq!(b.single_household.net_assets_median_manwon, 8100);
        assert_eq!(b.newlywed.annual_income_mean_manwon, 8225);
        assert_eq!(b.age_segments.len(), 5);
        assert_eq!(
            b.age_segment_for(30, 39).map(|s| s.median_manwon),
            Some(15460)
        );
        // Never allow substrings forbidden on published report.html ("부부", "검증", "자산 확인", "탈락").
        for forbidden in ["부부", "검증", "자산 확인", "탈락"] {
            assert!(
                !b.meta.newlywed_survey.contains(forbidden)
                    && !b.meta.primary_survey.contains(forbidden),
                "benchmark metadata contains forbidden substring {forbidden}"
            );
            for seg in &b.age_segments {
                assert!(!seg.label.contains(forbidden));
            }
        }
    }
}
