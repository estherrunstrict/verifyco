//! The three-year view and the Clean Pass through `verified_report`: the mean, the missing-year
//! fill, `years_used`, the variation and trend edges to the won, the weak year, the swap, and
//! the refusals.

use engine::{
    AllowanceToParents, Arrears, BirthYear, Check, CheckKind, MoneyBand, NetAssets, OtherTransfers,
    PercentileTable, RentByTransfer, Sex, SharedReport, ThreeYear, Trend, Variation, VerifiedInput,
    YearFigures, Years, verified_private_result, verified_report,
};
use serde_json::Value;

const TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");
const COUPLE_3Y: &str = include_str!("../../../fixtures/engine/couple-3y.json");
const COUPLE_GAP: &str = include_str!("../../../fixtures/engine/couple-gap.json");
const EXPECTED_3Y: &str = include_str!("../../../fixtures/engine/couple-3y.expected.json");
const EXPECTED_GAP: &str = include_str!("../../../fixtures/engine/couple-gap.expected.json");

const MAN: i64 = 10_000;

fn table() -> PercentileTable {
    serde_json::from_str(TABLE).unwrap()
}

fn couple(json: &str) -> (VerifiedInput, VerifiedInput) {
    let v: Value = serde_json::from_str(json).unwrap();
    (
        serde_json::from_value(v["a"].clone()).unwrap(),
        serde_json::from_value(v["b"].clone()).unwrap(),
    )
}

const CLEAR: Arrears = Arrears {
    national_tax: Check::Clear,
    local_tax: Check::Clear,
    health_insurance: Check::Clear,
};

/// A partner with no answers and no rent, so savings are take-home minus spending. Each year is
/// `(year, monthly take-home, monthly spending)` in won, stored as twelve times that.
fn partner(years: &[(i64, i64, i64)]) -> VerifiedInput {
    VerifiedInput {
        years: Years::new(
            years
                .iter()
                .map(|(y, t, s)| YearFigures::new(*y, 12 * t, 12 * s).unwrap())
                .collect(),
        )
        .unwrap(),
        net_assets: NetAssets::new(100_000_000).unwrap(),
        sex: Sex::Female,
        birth_year: BirthYear::new(1994).unwrap(),
        allowance_to_parents: AllowanceToParents::None,
        rent_by_transfer: RentByTransfer::None,
        other_transfers: OtherTransfers::None,
        arrears: CLEAR,
    }
}

fn report(a: &VerifiedInput, b: &VerifiedInput) -> SharedReport {
    let t = table();
    let r = verified_report(a, b, &t).unwrap();
    assert_eq!(
        r,
        verified_report(b, a, &t).unwrap(),
        "swap changed the report"
    );
    r
}

fn three(a: &VerifiedInput, b: &VerifiedInput) -> ThreeYear {
    report(a, b).three_year.unwrap()
}

fn band(from: i64, to: i64) -> (Option<i64>, Option<i64>) {
    (Some(from * MAN), Some(to * MAN))
}

fn bounds(b: MoneyBand) -> (Option<i64>, Option<i64>) {
    (b.from().map(|w| w.0), b.to().map(|w| w.0))
}

fn output(a: &VerifiedInput, b: &VerifiedInput) -> Value {
    let t = table();
    serde_json::json!({
        "a": { "private": verified_private_result(a, &t).unwrap() },
        "b": { "private": verified_private_result(b, &t).unwrap() },
        "shared": verified_report(a, b, &t).unwrap(),
    })
}

#[test]
fn fixtures_match_their_expected_files() {
    for (couple_json, expected) in [(COUPLE_3Y, EXPECTED_3Y), (COUPLE_GAP, EXPECTED_GAP)] {
        let (a, b) = couple(couple_json);
        let expected: Value = serde_json::from_str(expected).unwrap();
        assert_eq!(output(&a, &b), expected);
    }
}

#[test]
fn the_fixture_shows_three_years_and_three_checks() {
    let (a, b) = couple(COUPLE_3Y);
    let r = report(&a, &b);
    let y = r.three_year.unwrap();
    assert_eq!(y.years_used, 3);
    assert_eq!(y.variation, Some(Variation::Small));
    assert_eq!(y.trend, Some(Trend::Rising));
    let clean = r.clean_pass.unwrap();
    assert_eq!(clean.checked, CheckKind::ALL.to_vec());
    assert!(clean.all_clear);
}

/// Savings 100만, 100만, and 400만: each year alone sits in another band than the mean of 200만,
/// and the mean lands exactly on the 200만 edge.
#[test]
fn average_savings_is_the_band_of_the_mean() {
    let a = partner(&[
        (2023, 250 * MAN, 150 * MAN),
        (2024, 250 * MAN, 150 * MAN),
        (2025, 450 * MAN, 0),
    ]);
    let b = partner(&[(2023, 0, 0), (2024, 0, 0), (2025, 0, 0)]);
    let r = report(&a, &b);
    let y = r.three_year.unwrap();
    assert_eq!(bounds(y.average_savings), band(200, 300));
    assert_eq!(r.estimated_monthly_savings, y.average_savings);
    assert_eq!(bounds(y.weak_year_savings), band(100, 200));
}

#[test]
fn the_weak_year_is_the_lowest_combined_year() {
    let a = partner(&[
        (2023, 450 * MAN, 0),
        (2024, 150 * MAN, 0),
        (2025, 450 * MAN, 0),
    ]);
    let b = partner(&[(2023, 0, 0), (2024, 0, 0), (2025, 0, 0)]);
    // Coarse savings 400만, 100만, 400만: the mean is 300만, the weak year 100만.
    let y = three(&a, &b);
    assert_eq!(bounds(y.average_savings), band(300, 500));
    assert_eq!(bounds(y.weak_year_savings), band(100, 200));
}

#[test]
fn a_missing_year_counts_at_the_partners_mean() {
    let a = partner(&[
        (2023, 450 * MAN, 50 * MAN),
        (2024, 350 * MAN, 50 * MAN),
        (2025, 750 * MAN, 50 * MAN),
    ]);
    // B lacks 2024. B's mean take-home is the middle of 450만 and 250만, 350만.
    let gap = partner(&[(2023, 450 * MAN, 0), (2025, 250 * MAN, 0)]);
    let full = partner(&[
        (2023, 450 * MAN, 0),
        (2024, 350 * MAN, 0),
        (2025, 250 * MAN, 0),
    ]);
    let (with_gap, filled) = (report(&a, &gap), report(&a, &full));
    let (g, f) = (with_gap.three_year.unwrap(), filled.three_year.unwrap());
    assert_eq!((g.years_used, f.years_used), (2, 3));
    assert_eq!(g.average_savings, f.average_savings);
    assert_eq!(g.weak_year_savings, f.weak_year_savings);
    assert_eq!(g.variation, f.variation);
    assert_eq!(g.trend, f.trend);
    assert_eq!(
        with_gap.estimated_savings_rate,
        filled.estimated_savings_rate
    );
}

#[test]
fn years_used_is_the_fewer_years_and_one_year_hides_the_words() {
    let a = partner(&[
        (2023, 450 * MAN, 0),
        (2024, 450 * MAN, 0),
        (2025, 450 * MAN, 0),
    ]);
    let one = partner(&[(2025, 450 * MAN, 0)]);
    let y = three(&a, &one);
    assert_eq!(y.years_used, 1);
    assert_eq!((y.variation, y.trend), (None, None));
    let json = serde_json::to_value(&y).unwrap();
    assert!(json.get("variation").is_none() && json.get("trend").is_none());

    let two = partner(&[(2024, 450 * MAN, 0), (2025, 450 * MAN, 0)]);
    let y = three(&a, &two);
    assert_eq!(y.years_used, 2);
    assert!(y.variation.is_some() && y.trend.is_some());
}

/// B's last year moves one won across a flow-band edge. Each pair sits on the two sides of a
/// variation edge in `band.rs`.
#[test]
fn variation_changes_at_its_edges_to_the_won() {
    let var = |a_monthly: i64, b_first: i64, b_last_annual: i64| {
        let a = partner(&[(2024, a_monthly, 0), (2025, a_monthly, 0)]);
        let b = VerifiedInput {
            years: Years::new(vec![
                YearFigures::new(2024, 12 * b_first, 0).unwrap(),
                YearFigures::new(2025, b_last_annual, 0).unwrap(),
            ])
            .unwrap(),
            ..partner(&[(2025, 0, 0)])
        };
        three(&a, &b).variation.unwrap()
    };
    // Combined 900만 then 1100만: 100 / 1000 is exactly 10%. One won less: 900만 then 1000만.
    assert_eq!(var(450 * MAN, 450 * MAN, 72_000_000), Variation::Medium);
    assert_eq!(var(450 * MAN, 450 * MAN, 71_999_999), Variation::Small);
    // Combined 600만 then 1000만: 200 / 800 is exactly 25%. One won less: 600만 then 900만.
    assert_eq!(var(250 * MAN, 350 * MAN, 84_000_000), Variation::Large);
    assert_eq!(var(250 * MAN, 350 * MAN, 83_999_999), Variation::Medium);
}

#[test]
fn trend_changes_at_its_edges_to_the_won() {
    let trend = |b_first_annual: i64, b_last_annual: i64| {
        let a = partner(&[(2024, 1250 * MAN, 0), (2025, 1250 * MAN, 0)]);
        let b = VerifiedInput {
            years: Years::new(vec![
                YearFigures::new(2024, b_first_annual, 0).unwrap(),
                YearFigures::new(2025, b_last_annual, 0).unwrap(),
            ])
            .unwrap(),
            ..partner(&[(2025, 0, 0)])
        };
        three(&a, &b).trend.unwrap()
    };
    // 2000만 to 2100만 is exactly +5%. One won less keeps 2000만.
    assert_eq!(trend(90_000_000, 96_000_000), Trend::Rising);
    assert_eq!(trend(90_000_000, 95_999_999), Trend::Flat);
    // 2000만 to 1900만 is exactly -5%. One won more keeps 2000만.
    assert_eq!(trend(90_000_000, 83_999_999), Trend::Falling);
    assert_eq!(trend(90_000_000, 84_000_000), Trend::Flat);
}

#[test]
fn swapping_partners_keeps_the_report() {
    let (a, b) = couple(COUPLE_3Y);
    let t = table();
    assert_eq!(
        verified_report(&a, &b, &t).unwrap(),
        verified_report(&b, &a, &t).unwrap()
    );
    let (a, b) = couple(COUPLE_GAP);
    assert_eq!(
        verified_report(&a, &b, &t).unwrap(),
        verified_report(&b, &a, &t).unwrap()
    );
}

#[test]
fn a_failed_check_reaches_only_that_partner() {
    let (mut a, b) = couple(COUPLE_3Y);
    a.arrears.local_tax = Check::Found;
    let t = table();
    let shared = verified_report(&a, &b, &t).unwrap();
    let clean = shared.clean_pass.clone().unwrap();
    assert!(!clean.all_clear);
    assert_eq!(clean.checked, CheckKind::ALL.to_vec());
    let text = serde_json::to_string(&shared).unwrap();
    assert!(
        !text.contains("found") && !text.contains("failed"),
        "{text}"
    );
    assert_eq!(
        verified_private_result(&a, &t).unwrap().failed_checks,
        vec![CheckKind::LocalTax]
    );
    assert!(
        verified_private_result(&b, &t)
            .unwrap()
            .failed_checks
            .is_empty()
    );
}

#[test]
fn different_check_sets_are_refused() {
    let (mut a, b) = couple(COUPLE_3Y);
    a.arrears.local_tax = Check::NotChecked;
    let err = verified_report(&a, &b, &table()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "arrears: the two partners took different checks (local_tax); both must take the same checks"
    );
}

#[test]
fn no_check_taken_leaves_the_clean_pass_out() {
    let (mut a, mut b) = couple(COUPLE_3Y);
    for p in [&mut a, &mut b] {
        p.arrears = Arrears {
            national_tax: Check::NotChecked,
            local_tax: Check::NotChecked,
            health_insurance: Check::NotChecked,
        };
    }
    assert_eq!(report(&a, &b).clean_pass, None);
}

#[test]
fn years_refuse_four_a_repeat_none_and_a_wide_span() {
    let y = |year| YearFigures::new(year, 0, 0).unwrap();
    let err = |v: Vec<YearFigures>| Years::new(v).unwrap_err().to_string();
    assert_eq!(
        err(vec![y(2022), y(2023), y(2024), y(2025)]),
        "4 years given, at most 3"
    );
    assert_eq!(err(vec![y(2024), y(2024)]), "2024 appears twice");
    assert_eq!(err(vec![]), "no year given, at least 1");
    assert_eq!(
        err(vec![y(2022), y(2025)]),
        "run from 2022 to 2025, more than 3 consecutive years"
    );
    let sorted = Years::new(vec![y(2025), y(2023)]).unwrap();
    assert_eq!(sorted.as_slice()[0].year(), 2023);
}

#[test]
fn json_errors_name_the_field() {
    let mut v: Value = serde_json::from_str(COUPLE_3Y).unwrap();
    let years = v["b"]["years"].as_array_mut().unwrap();
    years.push(years[0].clone());
    let err = serde_json::from_value::<VerifiedInput>(v["b"].clone()).unwrap_err();
    assert!(err.to_string().starts_with("years: 4 years given"), "{err}");

    let mut v: Value = serde_json::from_str(COUPLE_3Y).unwrap();
    v["b"]["years"][0]["take_home_annual"] = serde_json::json!(-1);
    let err = serde_json::from_value::<VerifiedInput>(v["b"].clone()).unwrap_err();
    assert!(
        err.to_string().starts_with("years: take_home_annual -1"),
        "{err}"
    );
}

#[test]
fn a_couple_whose_years_do_not_fit_three_years_is_refused() {
    let a = partner(&[(2022, 0, 0), (2023, 0, 0)]);
    let b = partner(&[(2025, 0, 0)]);
    let err = verified_report(&a, &b, &table()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "years: together the partners' years run from 2022 to 2025, more than 3 consecutive years"
    );
}
