//! The fixture couple against its expected output, plus the edge rules the plan names.

use engine::{
    AllowanceToParents, BirthYear, Check, MissingSegment, NetAssets, OtherTransfers, PartnerInput,
    PercentileTable, PrivateResult, RentByTransfer, SharedReport, Tier, VerifiedInput,
    private_result, shared_report, verified_report,
};
use serde::Serialize;
use serde_json::{Value, json};

const TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");
const COUPLE: &str = include_str!("../../../fixtures/engine/couple-a.json");
const EXPECTED: &str = include_str!("../../../fixtures/engine/couple-a.expected.json");
const COUPLE_3Y: &str = include_str!("../../../fixtures/engine/couple-3y.json");
const COUPLE_GAP: &str = include_str!("../../../fixtures/engine/couple-gap.json");

fn table() -> PercentileTable {
    serde_json::from_str(TABLE).expect("synthetic table parses")
}

fn couple() -> (PartnerInput, PartnerInput) {
    let v: Value = serde_json::from_str(COUPLE).unwrap();
    (
        serde_json::from_value(v["a"].clone()).unwrap(),
        serde_json::from_value(v["b"].clone()).unwrap(),
    )
}

fn output(a: &PartnerInput, b: &PartnerInput, t: &PercentileTable) -> Value {
    json!({
        "a": { "private": private_result(a, t).unwrap() },
        "b": { "private": private_result(b, t).unwrap() },
        "shared": shared_report(a, b, t).unwrap(),
    })
}

#[test]
fn fixture_matches_expected_in_every_field() {
    let t = table();
    let (a, b) = couple();
    let expected: Value = serde_json::from_str(EXPECTED).unwrap();
    let got = output(&a, &b, &t);
    for side in ["a", "b"] {
        for (field, want) in expected[side]["private"].as_object().unwrap() {
            assert_eq!(&got[side]["private"][field], want, "{side}.private.{field}");
        }
    }
    for (field, want) in expected["shared"].as_object().unwrap() {
        assert_eq!(&got["shared"][field], want, "shared.{field}");
    }
    assert_eq!(got, expected);
}

#[test]
fn swapping_partners_keeps_the_shared_report() {
    let t = table();
    let (a, b) = couple();
    assert_eq!(
        shared_report(&a, &b, &t).unwrap(),
        shared_report(&b, &a, &t).unwrap()
    );
}

#[test]
fn tier_changes_exactly_at_the_cutoff() {
    let t = table();
    let (a, mut b) = couple();
    for tier in [Tier::Stable, Tier::Prime, Tier::Premier] {
        let (Some(floor), _) = t.tier_bounds(a.birth_year, b.birth_year, tier).unwrap() else {
            panic!("{tier:?} has a floor");
        };
        b.net_assets = NetAssets::new(floor.0 - a.net_assets.won().0 - 1).unwrap();
        assert!(shared_report(&a, &b, &t).unwrap().tier < tier);
        b.net_assets = NetAssets::new(floor.0 - a.net_assets.won().0).unwrap();
        assert_eq!(shared_report(&a, &b, &t).unwrap().tier, tier);
    }
}

#[test]
fn negative_net_assets_are_in_the_lowest_percentile() {
    let t = table();
    let (mut a, _) = couple();
    a.net_assets = NetAssets::new(-30_000_000).unwrap();
    let private = private_result(&a, &t).unwrap();
    assert_eq!((private.percentile, private.top_percent), (0, 100));
}

#[test]
fn highest_answers_lower_the_savings_band() {
    let t = table();
    let (mut a, mut b) = couple();
    let before = shared_report(&a, &b, &t).unwrap().estimated_monthly_savings;
    for p in [&mut a, &mut b] {
        p.allowance_to_parents = AllowanceToParents::From1500k;
        p.rent_by_transfer = RentByTransfer::From1500k;
        p.other_transfers = OtherTransfers::From1500k;
    }
    let after = shared_report(&a, &b, &t).unwrap().estimated_monthly_savings;
    assert!(
        after.to().unwrap() <= before.from().unwrap(),
        "{after:?} vs {before:?}"
    );
}

#[test]
fn a_birth_year_outside_the_table_names_the_segment() {
    let t = table();
    let (mut a, b) = couple();
    a.birth_year = BirthYear::new(2010).unwrap();
    let err = private_result(&a, &t).unwrap_err();
    assert!(matches!(err, MissingSegment::Single { age: 16, .. }));
    assert!(
        err.to_string()
            .contains("single-person households, female, age 16")
    );
    let mut old = b;
    old.birth_year = BirthYear::new(1930).unwrap();
    let err = shared_report(&a, &old, &t).unwrap_err();
    assert!(err.to_string().contains("householder age 96"));
}

#[test]
fn table_rejects_bad_cutoffs() {
    let mut v: Value = serde_json::from_str(TABLE).unwrap();
    v["segments"][0]["cutoffs"].as_array_mut().unwrap().pop();
    let err = serde_json::from_value::<PercentileTable>(v).unwrap_err();
    assert!(err.to_string().contains("98 cutoffs, expected 99"), "{err}");

    let mut v: Value = serde_json::from_str(TABLE).unwrap();
    v["segments"][0]["cutoffs"][10] = json!(i64::MAX);
    let err = serde_json::from_value::<PercentileTable>(v).unwrap_err();
    assert!(
        err.to_string().contains("cutoff 12 is below cutoff 11"),
        "{err}"
    );

    let mut v: Value = serde_json::from_str(TABLE).unwrap();
    v["reference_date"] = json!("2026-99-99");
    let err = serde_json::from_value::<PercentileTable>(v).unwrap_err();
    assert!(err.to_string().contains("not YYYY-MM-DD"), "{err}");

    let mut v: Value = serde_json::from_str(TABLE).unwrap();
    let first = v["segments"][0].clone();
    v["segments"].as_array_mut().unwrap().push(first);
    let err = serde_json::from_value::<PercentileTable>(v).unwrap_err();
    assert!(err.to_string().contains("overlaps"), "{err}");
}

#[test]
fn input_rejects_out_of_range_amounts() {
    let v: Value = serde_json::from_str(COUPLE).unwrap();
    let mut a = v["a"].clone();
    a["take_home_monthly"] = json!(-1);
    let err = serde_json::from_value::<PartnerInput>(a).unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
}

#[test]
fn table_round_trips_through_serde() {
    let t = table();
    let again: PercentileTable = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
    assert_eq!(t, again);
}

/// The CLI's output shape, in its field order.
#[derive(Serialize)]
struct Side {
    private: PrivateResult,
}

#[derive(Serialize)]
struct Output {
    a: Side,
    b: Side,
    shared: SharedReport,
}

#[test]
fn the_phase_0_fixture_is_unchanged_byte_for_byte() {
    let t = table();
    let (a, b) = couple();
    let out = Output {
        a: Side {
            private: private_result(&a, &t).unwrap(),
        },
        b: Side {
            private: private_result(&b, &t).unwrap(),
        },
        shared: shared_report(&a, &b, &t).unwrap(),
    };
    assert_eq!(serde_json::to_string_pretty(&out).unwrap() + "\n", EXPECTED);
}

fn verified(json: &str) -> (VerifiedInput, VerifiedInput) {
    let v: Value = serde_json::from_str(json).unwrap();
    (
        serde_json::from_value(v["a"].clone()).unwrap(),
        serde_json::from_value(v["b"].clone()).unwrap(),
    )
}

/// Every object key in `v`, at any depth, and every number.
fn walk(v: &Value, keys: &mut Vec<String>, numbers: &mut Vec<i64>) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                keys.push(k.clone());
                walk(v, keys, numbers);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| walk(v, keys, numbers)),
        Value::Number(n) => numbers.extend(n.as_i64()),
        _ => {}
    }
}

#[test]
fn a_verified_shared_report_names_no_partner_and_no_year() {
    let t = table();
    for json in [COUPLE_3Y, COUPLE_GAP] {
        let (mut a, b) = verified(json);
        a.arrears.local_tax = Check::Found;
        let shared = serde_json::to_value(verified_report(&a, &b, &t).unwrap()).unwrap();
        let (mut keys, mut numbers) = (Vec::new(), Vec::new());
        walk(&shared, &mut keys, &mut numbers);
        for key in &keys {
            let k = key.to_lowercase();
            assert!(
                !["a", "b", "year", "partner"].contains(&k.as_str())
                    && !k.contains("partner")
                    && !k.starts_with("a_")
                    && !k.starts_with("b_")
                    && !k.chars().any(|c| c.is_ascii_digit()),
                "shared key {key:?} names a partner or a year"
            );
        }
        let years: Vec<i64> = [&a, &b]
            .iter()
            .flat_map(|p| p.years.as_slice().iter().map(|y| i64::from(y.year())))
            .collect();
        assert!(
            !numbers.iter().any(|n| years.contains(n)),
            "a shared value is an income year: {numbers:?}"
        );
    }
}
