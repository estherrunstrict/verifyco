//! Building a table directly: the same checks as deserializing, plus the tier-width rule.

use engine::{NARROWEST_NET_ASSET_TIER, PercentileTable, SegmentKey, TableError, Tier, Won};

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
