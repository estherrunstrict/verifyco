//! Building a table directly: the same checks as deserializing, plus the tier-width rule.

use engine::{
    Method, NARROWEST_NET_ASSET_TIER, PartnerInput, PercentileTable, SegmentKey, TableError, Tier,
    Won, private_result, shared_report,
};

const TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");

fn couple() -> SegmentKey {
    SegmentKey::Couple {
        householder_age_from: 30,
        householder_age_to: 34,
    }
}

/// Cutoffs `step` won apart, then `flat` from percentile 40 to 70.
fn cutoffs(step: i64, flat: bool) -> Vec<Won> {
    (1..=99)
        .map(|p| {
            let p = if flat && (40..=70).contains(&p) {
                40
            } else {
                p
            };
            Won(p * step)
        })
        .collect()
}

fn new(segments: Vec<(SegmentKey, Vec<Won>)>) -> Result<PercentileTable, TableError> {
    PercentileTable::new(2026, "2026-03-31".into(), "test".into(), segments)
}

#[test]
fn new_rebuilds_the_committed_table() {
    let t: PercentileTable = serde_json::from_str(TABLE).unwrap();
    let segments = t.segments().map(|(k, c)| (k, c.to_vec())).collect();
    let again = PercentileTable::new(
        t.survey_year(),
        t.reference_date().to_string(),
        t.source().to_string(),
        segments,
    )
    .unwrap();
    assert_eq!(t, again);
}

#[test]
fn a_couple_tier_narrower_than_the_minimum_is_refused() {
    assert!(new(vec![(couple(), cutoffs(10_000_000, false))]).is_ok());
    let err = new(vec![(couple(), cutoffs(10_000_000, true))]).unwrap_err();
    assert_eq!(
        err,
        TableError::NarrowTier {
            segment: couple(),
            tier: Tier::Stable,
            width: 0,
        }
    );
    // PRIME spans percentiles 70 to 90: 20 steps. Exactly the minimum passes; one won less fails.
    let step = NARROWEST_NET_ASSET_TIER.0 / 20;
    assert!(new(vec![(couple(), cutoffs(step, false))]).is_ok());
    let mut short = cutoffs(step, false);
    for c in &mut short[89..] {
        c.0 -= 1;
    }
    assert!(matches!(
        new(vec![(couple(), short)]),
        Err(TableError::NarrowTier {
            tier: Tier::Prime,
            ..
        })
    ));
}

#[test]
fn a_flat_single_segment_is_allowed() {
    let single = SegmentKey::Single {
        sex: engine::Sex::Female,
        age_from: 20,
        age_to: 24,
    };
    assert!(new(vec![(single, vec![Won(0); 99])]).is_ok());
}

#[test]
fn a_narrow_tier_in_json_is_refused_too() {
    let flat = vec![5_000_000i64; 99];
    let json = serde_json::json!({
        "survey_year": 2026,
        "reference_date": "2026-03-31",
        "source": "test",
        "segments": [{"household": "couple", "householder_age_from": 30, "householder_age_to": 34, "cutoffs": flat}],
    });
    let err = serde_json::from_value::<PercentileTable>(json).unwrap_err();
    assert!(err.to_string().contains("tier is 0 won wide"), "{err}");
}

const KOSIS_TABLE: &str = include_str!("../../../tables/kosis-2026.json");

#[test]
fn a_table_without_a_method_is_microdata_and_writes_none() {
    let t: PercentileTable = serde_json::from_str(TABLE).unwrap();
    assert_eq!(t.method(), Method::Microdata);
    let json = serde_json::to_value(&t).unwrap();
    assert!(json.get("method").is_none(), "{json}");
}

#[test]
fn the_published_table_keeps_its_method() {
    let t: PercentileTable = serde_json::from_str(KOSIS_TABLE).unwrap();
    assert_eq!(t.method(), Method::PublishedScaled);
    let again: PercentileTable = serde_json::from_value(serde_json::to_value(&t).unwrap()).unwrap();
    assert_eq!(t, again);
    assert!(t.source_line().contains("2026년 조사, 2026-03-31 기준"));
    let a = t
        .attribution()
        .expect("the published table names its KOSIS source");
    assert_eq!(a.table_id, "DT_1HDAAA21");
    assert!(a.url.ends_with("tblId=DT_1HDAAA21"), "{}", a.url);
}

#[test]
fn a_table_without_an_attribution_writes_none_and_cites_nothing() {
    let t: PercentileTable = serde_json::from_str(TABLE).unwrap();
    assert!(t.attribution().is_none());
    assert!(t.citation().is_none());
    let json = serde_json::to_value(&t).unwrap();
    assert!(json.get("attribution").is_none(), "{json}");
}

#[test]
fn an_attribution_missing_a_part_or_naming_another_table_is_refused() {
    for (field, value) in [
        ("table_id", ""),
        ("compiled_on", " "),
        (
            "url",
            "http://kosis.kr/statHtml/statHtml.do?tblId=DT_1HDAAA21",
        ),
        ("table_id", "DT_1HDAAA04"),
    ] {
        let mut json: serde_json::Value = serde_json::from_str(KOSIS_TABLE).unwrap();
        json["attribution"][field] = value.into();
        let err = serde_json::from_value::<PercentileTable>(json).unwrap_err();
        assert!(err.to_string().contains("attribution"), "{field}: {err}");
    }
}

#[test]
fn both_results_cite_the_published_table_and_nothing_else() {
    let kosis: PercentileTable = serde_json::from_str(KOSIS_TABLE).unwrap();
    let synthetic: PercentileTable = serde_json::from_str(TABLE).unwrap();
    let (a, b) = (person(81_000_000, 1994), person(90_000_000, 1992));
    let citation = kosis.citation().unwrap();
    assert_eq!(
        (citation.survey_year, citation.reference_date.as_str()),
        (2026, "2026-03-31")
    );
    assert_eq!(
        private_result(&a, &kosis).unwrap().citation,
        Some(citation.clone())
    );
    assert_eq!(
        shared_report(&a, &b, &kosis).unwrap().citation,
        Some(citation)
    );
    assert_eq!(private_result(&a, &synthetic).unwrap().citation, None);
    assert_eq!(shared_report(&a, &b, &synthetic).unwrap().citation, None);
}

#[test]
fn an_unknown_method_is_refused() {
    let mut json: serde_json::Value = serde_json::from_str(TABLE).unwrap();
    json["method"] = "guessed".into();
    assert!(serde_json::from_value::<PercentileTable>(json).is_err());
}

fn person(net: i64, birth_year: i64) -> PartnerInput {
    serde_json::from_value(serde_json::json!({
        "net_assets": net, "take_home_monthly": 3_000_000, "spending_monthly": 1_000_000,
        "sex": "male", "birth_year": birth_year, "allowance_to_parents": "none",
        "rent_by_transfer": "none", "other_transfers": "none"
    }))
    .unwrap()
}

/// A fitted curve is not precise to one point, so the private percentile moves in steps of 5.
#[test]
fn a_published_private_percentile_moves_in_steps_of_five() {
    let t: PercentileTable = serde_json::from_str(KOSIS_TABLE).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for net in (-100_000_000..3_000_000_000i64).step_by(7_000_000) {
        let private = private_result(&person(net, 1994), &t).unwrap();
        assert_eq!(private.percentile % 5, 0, "{net}: {}", private.percentile);
        assert_eq!(private.top_percent, 100 - private.percentile);
        assert_eq!(private.method, Method::PublishedScaled);
        seen.insert(private.percentile);
    }
    assert!(seen.len() >= 15, "{seen:?}");
    // The 1인 median, 8,100만원, is the 50th cutoff.
    assert_eq!(
        private_result(&person(81_000_000, 1994), &t)
            .unwrap()
            .percentile,
        50
    );
    assert_eq!(
        private_result(&person(80_990_000, 1994), &t)
            .unwrap()
            .percentile,
        45
    );
}

#[test]
fn a_microdata_private_percentile_keeps_one_point_steps() {
    let t: PercentileTable = serde_json::from_str(TABLE).unwrap();
    let odd = (0..3_000_000_000i64)
        .step_by(5_000_000)
        .map(|net| private_result(&person(net, 1994), &t).unwrap())
        .find(|p| p.percentile % 5 != 0);
    let odd = odd.expect("a microdata table shows single points");
    assert_eq!(odd.method, Method::Microdata);
    let json = serde_json::to_value(&odd).unwrap();
    assert!(json.get("method").is_none());
}

#[test]
fn a_report_carries_its_method_and_old_reports_read_as_microdata() {
    let t: PercentileTable = serde_json::from_str(KOSIS_TABLE).unwrap();
    let report = shared_report(&person(300_000_000, 1990), &person(0, 1994), &t).unwrap();
    assert_eq!(report.method, Method::PublishedScaled);
    let mut json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["method"], "published-scaled");
    json.as_object_mut().unwrap().remove("method");
    let old: engine::SharedReport = serde_json::from_value(json).unwrap();
    assert_eq!(old.method, Method::Microdata);
}
