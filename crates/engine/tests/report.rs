//! The fixture couple against its expected output, plus the edge rules the plan names.

use engine::{
    AllowanceToParents, BirthYear, MissingSegment, NetAssets, OtherTransfers, PartnerInput,
    PercentileTable, RentByTransfer, Tier, private_result, shared_report,
};
use serde_json::{Value, json};

const TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");
const COUPLE: &str = include_str!("../../../fixtures/engine/couple-a.json");
const EXPECTED: &str = include_str!("../../../fixtures/engine/couple-a.expected.json");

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
